// Step 0: shows that the server answers. The library view replaces this.
const status = document.getElementById('status');
try {
  const res = await fetch('api/health');
  if (!res.ok) throw new Error(res.statusText);
  const h = await res.json();
  status.textContent = `Version ${h.version} is running. No music indexed yet.`;
} catch (e) {
  status.textContent = `The server did not answer (${e.message}).`;
}
