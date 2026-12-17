// Who is signed in, and what they may do. Set once at start (see main.js);
// the server checks every request itself, so this only tidies the page.

let user = { admin: false, add_music: false, fix_library: false, name: '' };

export function set(u) {
  if (u) user = u;
  for (const node of document.querySelectorAll('[data-needs]')) node.hidden = !may(node.dataset.needs);
  document.body.classList.toggle('listener', !may('add_music') && !may('fix_library'));
}

/// An admin may do everything.
export const may = (what) => user.admin || !!user[what];
export const me = () => user;
