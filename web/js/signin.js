// The sign-in screen. Nothing else in the page runs until it is passed.
//
// The first time (no password yet), and when the admin's password is
// forgotten, a setup code from the server (`aoede setup-code`) lets you
// choose one. Once there is more than one person, it asks for a name too.

import { api, el } from './api.js';

const $ = (id) => document.getElementById(id);
let mode = 'login';
let info = null;

function show(m) {
  mode = m;
  const setup = mode === 'setup';
  $('signin-title').textContent = setup ? (info.password_set ? 'Set a new password' : 'Welcome to Aoede') : 'Sign in to Aoede';
  $('signin-intro').replaceChildren(...(setup
    ? [
      info.password_set ? 'This sets the first admin\'s password; anyone else asks an admin for a new one. You need a setup code from the server: '
        : 'First, choose a password. You need a setup code from the server: ',
      'as root on the Aoede server, run:', el('code', { class: 'block', text: 'runuser -u aoede -- aoede setup-code' }),
    ]
    : []));
  const named = !setup && info.people > 1;
  $('signin-name-row').hidden = !named;
  $('signin-name').required = named;
  if (named && !$('signin-name').value) $('signin-name').value = localStorage.getItem('aoede.name') ?? '';
  $('signin-code-row').hidden = !setup;
  $('signin-again-row').hidden = !setup;
  $('signin-code').required = setup;
  $('signin-again').required = setup;
  $('signin-password').autocomplete = setup ? 'new-password' : 'current-password';
  $('signin-password').minLength = setup ? info.min_password : 0;
  $('signin-password-label').textContent = setup ? `New password (at least ${info.min_password} characters)` : 'Password';
  $('signin-go').textContent = setup ? 'Set password and sign in' : 'Sign in';
  $('signin-switch').textContent = setup ? 'Back to signing in' : 'Forgot the password?';
  $('signin-switch').hidden = setup && !info.password_set;
  $('signin-error').textContent = '';
  $('signin-https').hidden = info.https || location.protocol === 'https:' || ['localhost', '127.0.0.1'].includes(location.hostname);
  (setup ? $('signin-code') : named && !$('signin-name').value ? $('signin-name') : $('signin-password')).focus();
}

async function submit(e, done) {
  e.preventDefault();
  const setup = mode === 'setup';
  const password = $('signin-password').value;
  if (setup && password !== $('signin-again').value) {
    $('signin-error').textContent = 'The two passwords differ.';
    return;
  }
  $('signin-go').disabled = true;
  try {
    const name = $('signin-name-row').hidden ? '' : $('signin-name').value.trim();
    const body = { password, keep: $('signin-keep').checked, ...(setup ? { code: $('signin-code').value } : { name }) };
    await api(setup ? 'setup' : 'login', { method: 'POST', body: JSON.stringify(body), signingIn: true });
    if (name) localStorage.setItem('aoede.name', name);
    $('signin-form').reset();
    $('signin').hidden = true;
    document.body.classList.remove('signing-in');
    done();
  } catch (err) {
    $('signin-error').textContent = err.message;
    $('signin-password').select();
  } finally {
    $('signin-go').disabled = false;
  }
}

/// Resolves once signed in, with who it is.
export async function ready() {
  // A session that ends while the page is open (signed out elsewhere, the
  // password changed): start the page again, which asks for it.
  addEventListener('aoede-signed-out', () => location.reload());
  info = await api('session', { signingIn: true });
  if (info.signed_in) return info.user;
  document.body.classList.add('signing-in');
  $('signin').hidden = false;
  await new Promise((resolve) => {
    $('signin-form').addEventListener('submit', (e) => submit(e, resolve));
    $('signin-switch').addEventListener('click', () => show(mode === 'setup' ? 'login' : 'setup'));
    show(info.password_set ? 'login' : 'setup');
  });
  return (await api('session', { signingIn: true })).user;
}

export async function signOut() {
  await api('logout', { method: 'POST' }).catch(() => {});
  location.reload();
}
