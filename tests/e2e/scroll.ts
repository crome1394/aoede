// Scrolling a long list (150,000 songs) the way a hand does: a fast fling
// through it, then a stop. The rows where it stopped must show soon, even
// on a slow link. Run by run.sh after flows.ts, which set the password.
import puppeteer from "npm:puppeteer-core@23.11.1";

const BASE = Deno.env.get("AOEDE_URL") ?? "http://127.0.0.1:3951";
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
let failed = 0;
const check = (name: string, ok: boolean, extra: unknown = "") => {
  console.log(`${ok ? "ok  " : "FAIL"} ${name} ${ok ? "" : JSON.stringify(extra)}`);
  if (!ok) failed++;
};

const browser = await puppeteer.launch({
  executablePath: Deno.env.get("CHROME") ?? "/usr/bin/google-chrome-stable",
  headless: true,
  args: ["--no-sandbox"],
});
const p = await browser.newPage();
await p.setViewport({ width: 1300, height: 900 });
p.on("pageerror", (e) => { console.log("PAGEERROR:", e.message); failed++; });
await p.goto(BASE, { waitUntil: "networkidle0" });
if (await p.$eval("#signin-name-row", (e) => !(e as HTMLElement).hidden)) await p.type("#signin-name", "admin");
await p.type("#signin-password", "a test password");
await p.keyboard.press("Enter");
await p.waitForSelector(".tl-row:not(.loading)", { timeout: 10000 });
await sleep(500);

// A link like the server's over the internet: every request waits a while.
const cdp = await p.createCDPSession();
await cdp.send("Network.enable");
await cdp.send("Network.emulateNetworkConditions", { offline: false, latency: 150, downloadThroughput: -1, uploadThroughput: -1 });
let pages = 0;
p.on("request", (r) => { if (r.url().includes("/api/tracks?")) pages++; });

const settled = () => p.evaluate(() => {
  const rows = [...document.querySelectorAll(".tl-rows .tl-row")];
  return rows.length > 0 && rows.every((r) => !r.classList.contains("loading"));
});

for (const round of [1, 2, 3]) {
  pages = 0;
  // 40 steps over two seconds, ending somewhere new each round.
  const end = 0.2 + round * 0.2;
  for (let i = 1; i <= 40; i++) {
    await p.$eval(".tl-body", (b, f) => { b.scrollTop = (b.scrollHeight - b.clientHeight) * f; b.dispatchEvent(new Event("scroll")); }, end * i / 40);
    await sleep(50);
  }
  const t0 = Date.now();
  let shown = false;
  while (Date.now() - t0 < 15000) {
    if (await settled()) { shown = true; break; }
    await sleep(50);
  }
  const ms = Date.now() - t0;
  console.log(`     (fling ${round}: rows showed ${ms} ms after stopping; ${pages} page requests)`);
  check(`after a fling the rows where it stopped show within 2 s (${round})`, shown && ms < 2000, { ms, pages });
}

// Reading along: a steady, slow scroll keeps its rows filled in as it goes.
{
  let blank = 0, samples = 0;
  for (let i = 0; i < 100; i++) {
    await p.$eval(".tl-body", (b) => { b.scrollTop += 90; b.dispatchEvent(new Event("scroll")); });
    await sleep(30);
    samples++;
    if (!(await settled())) blank++;
  }
  console.log(`     (slow scroll: rows not yet there in ${blank} of ${samples} moments)`);
  check("a slow scroll keeps its rows filled in", blank <= 15, { blank, samples });
}

await browser.close();
if (failed) {
  console.log(`${failed} check(s) failed`);
  Deno.exit(1);
}
console.log("all checks passed");
