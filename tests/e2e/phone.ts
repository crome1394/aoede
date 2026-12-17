// Browser test as a phone: touch only, and sound only after a tap (as
// Chrome on Android). Run by run.sh after flows.ts, which set the password.
import puppeteer, { KnownDevices } from "npm:puppeteer-core@23.11.1";

const OUT = Deno.args[0];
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
  args: ["--no-sandbox", "--autoplay-policy=user-gesture-required"],
});
const p = await browser.newPage();
await p.emulate(KnownDevices["Pixel 5"]);
// Notes the state of every AudioContext made, to see whether sound runs.
await p.evaluateOnNewDocument(() => {
  const w = window as any;
  w.__contexts = [];
  const Real = w.AudioContext;
  w.AudioContext = class extends Real {
    constructor(...a: unknown[]) {
      super(...a);
      w.__contexts.push(this);
    }
  };
});
p.on("pageerror", (e) => { console.log("PAGEERROR:", e.message); failed++; });
p.on("console", (m) => { if (m.type() === "error" || m.type() === "warn") console.log("console:", m.text()); });

await p.goto(BASE, { waitUntil: "networkidle0" });
// flows.ts added a second person, so the name is asked.
if (await p.$eval("#signin-name-row", (e) => !(e as HTMLElement).hidden)) await p.type("#signin-name", "admin");
await p.type("#signin-password", "a test password");
await p.keyboard.press("Enter");
await p.waitForSelector(".tl-row:not(.loading)", { timeout: 10000 }).catch(() => {});
await sleep(800);

const state = () => p.evaluate(() => ({
  title: document.getElementById("np-title")!.textContent,
  now: document.getElementById("np-now")!.textContent,
  play: document.getElementById("np-play")!.textContent,
  contexts: (window as any).__contexts.map((c: AudioContext) => c.state),
}));

// Starting a song from the list with a double tap.
// The sidebar starts folded on a phone, opens over the page, and folds
// again once a library is chosen in it.
const sideShown = () => p.$eval("#side", (e) => getComputedStyle(e).display !== "none");
check("the sidebar starts folded on a phone", !(await sideShown()));
await p.tap("#toggle-side");
await sleep(300);
check("the sidebar button opens it", await sideShown());
const music = await p.evaluate(() => {
  const b = [...document.querySelectorAll(".side li")].find((li) => li.textContent === "Music")!.getBoundingClientRect();
  return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
});
await p.touchscreen.tap(music.x, music.y);
await sleep(1000);
check("choosing a library folds it again", !(await sideShown()));
const rect = await p.evaluate(() => {
  const r = [...document.querySelectorAll(".tl-row:not(.loading)")].find((r) => r.textContent!.includes("Say You, Say Me"));
  const b = r?.getBoundingClientRect();
  return b ? { x: b.x, y: b.y, w: b.width, h: b.height } : [...document.querySelectorAll(".tl-row")].map((r) => r.textContent).slice(0, 5);
}) as any;
if (!rect.w) console.log("rows:", rect);
const x = rect.x + Math.min(rect.w / 3, 150), y = rect.y + rect.h / 2;
await p.touchscreen.tap(x, y);
await sleep(80);
await p.touchscreen.tap(x, y);
await sleep(3000);
const s = await state();
check("a double tap on a song plays it, with sound", s.title === "Say You, Say Me" && s.play === "❚❚" && s.now !== "0:00" && s.contexts.every((c: string) => c === "running"), s);

await p.screenshot({ path: `${OUT}/phone.png` });
await p.tap("#toggle-side");
await sleep(300);
await p.screenshot({ path: `${OUT}/phone-sidebar.png` });

await browser.close();
Deno.exit(failed ? 1 : 0);
