// Browser test of the library view against a throwaway server (see run.sh).
// Prints one line per check and saves screenshots in the folder given.
import puppeteer from "npm:puppeteer-core@23.11.1";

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
  args: ["--no-sandbox", "--autoplay-policy=no-user-gesture-required"],
});
const p = await browser.newPage();
p.on("pageerror", (e) => { console.log("PAGEERROR:", e.message); failed++; });
p.on("console", (m) => {
  // Albums without a picture answer 404 by design.
  if ((m.type() === "error" || m.type() === "warning") && !m.text().includes("404")) { console.log("CONSOLE:", m.text()); failed++; }
});
const text = (sel: string) => p.$eval(sel, (e) => e.textContent || "");
const texts = (sel: string) => p.$$eval(sel, (es) => es.map((e) => e.textContent || ""));
const shot = (name: string) => p.screenshot({ path: `${OUT}/${name}.png` });
const pick = async (level: string, label: string) => {
  // The columns can take a moment to fill on a big library.
  await p.waitForFunction((level, label) => [...document.querySelectorAll(`ul[data-level="${level}"] li`)].some((x) => x.textContent!.startsWith(label)),
    { timeout: 5000 }, level, label).catch(() => {});
  const ok = await p.evaluate((level, label) => {
    const li = [...document.querySelectorAll(`ul[data-level="${level}"] li`)].find((x) => x.textContent!.startsWith(label));
    li?.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    return !!li;
  }, level, label);
  if (!ok) { console.log("FAIL no entry", level, label); failed++; }
  await sleep(500);
};

await p.setViewport({ width: 1360, height: 860 });
await p.goto(BASE, { waitUntil: "networkidle0" });
// Long names must never widen the page or scroll it sideways.
const sideways = () => p.evaluate(() => ({
  page: document.documentElement.scrollWidth - innerWidth,
  left: document.documentElement.scrollLeft + document.body.scrollLeft,
}));

// The whole collection: 150,005 songs, only the visible rows in the page.
check("count shows every song", (await text("#count")).startsWith("150,007 songs"), await text("#count"));
const rendered = (await p.$$(".tl-row")).length;
check("only visible rows are drawn", rendered > 10 && rendered < 80, rendered);
await shot("songs");

// Jump to the end with the keyboard: the last rows load.
await p.click(".tl-body");
await p.keyboard.press("End");
await p.waitForFunction(() => {
  const sel = document.querySelector(".tl-row.sel");
  return sel && !sel.classList.contains("loading");
}, { timeout: 5000 }).catch(() => {});
const last = await texts(".tl-row.sel > div");
check("End selects the last song", last.length > 0 && !last.includes("·"), last);
check("songs without an artist sort last", last.includes("DJ Scorch - The best of Forever Hardcore part 1"), last);

// Column browser: a genre narrows artists; the compilation stays one album.
await pick("genre", "Pop");
check("Pop has Various Artists", (await texts('ul[data-level="artist"] li')).some((t) => t.startsWith("Various Artists")));
await pick("artist", "Various Artists");
const albums = await texts('ul[data-level="album"] li');
check("compilation is one album without disc marker", albums.filter((t) => t.startsWith("Hits of 1985")).length === 1, albums);
await pick("genre", "Soundtrack");
await pick("album", "An Album Name");
check("long names do not widen the page", JSON.stringify(await sideways()) === '{"page":0,"left":0}', await sideways());
await pick("genre", "Pop");
await pick("artist", "Various Artists");
check("two songs listed", (await text("#count")).startsWith("2 songs"), await text("#count"));
await shot("browser");

// Back to everything, then search.
await pick("genre", "All");
await p.focus("#q");
await p.keyboard.type("derez");
await sleep(800);
check("search finds Derezzed", (await text("#count")).startsWith("1 song,"), await text("#count"));
const row = await texts(".tl-row > div");
check("search result row", row.includes("Derezzed"), row);
await p.keyboard.press("Escape");
await sleep(600);

// Albums view: the box set split in two folders is one album with its cover.
await p.keyboard.press("v");
await sleep(400);
await p.evaluate(() => {
  for (const li of document.querySelectorAll('.side li')) if (li.textContent === "Music") (li as HTMLElement).click();
});
await sleep(1200);
const names = await texts(".album .name");
check("albums of the Music library", names.includes("TRON: Legacy") && names.includes("Hits of 1985") && names.length === 5, names);
check("page never scrolls sideways", JSON.stringify(await sideways()) === '{"page":0,"left":0}', await sideways());
const art = await p.$$eval(".album img.art", (imgs) => imgs.map((i) => (i as HTMLImageElement).naturalWidth));
check("covers load from the folder pictures", art.filter((w) => w === 200).length === 2, art);
await shot("albums");

// Opening an album lists its songs.
await p.evaluate(() => {
  const card = [...document.querySelectorAll(".album")].find((c) => c.textContent!.includes("TRON"));
  card!.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
});
await sleep(800);
const tron = await texts(".tl-row > div");
check("album opens as songs", tron.includes("Overture") && tron.includes("Derezzed"), tron);

// Playing. A converted song (WMA): plays, and seeking restarts the stream later on.
const playing = () => p.evaluate(() => ({
  title: document.getElementById("np-title")!.textContent,
  now: document.getElementById("np-now")!.textContent,
  play: document.getElementById("np-play")!.textContent,
  converted: !document.getElementById("np-conv")!.hidden,
}));
const seconds = (t: string) => t.split(":").reduce((a, x) => a * 60 + Number(x), 0);
await p.evaluate(() => (document.querySelector('.side li') as HTMLElement).click());
await sleep(500);
await p.keyboard.press("/");
await p.keyboard.type("converted");
await sleep(800);
await p.keyboard.press("Enter");
await p.keyboard.press("Enter");
await p.waitForFunction(() => document.getElementById("np-now")!.textContent !== "0:00", { timeout: 10000 }).catch(() => {});
let np = await playing();
check("a converted song plays", np.title === "Converted Tune" && np.converted && np.play === "❚❚" && seconds(np.now!) >= 1, np);
await p.evaluate(() => {
  const s = document.getElementById("np-seek") as HTMLInputElement;
  s.value = "60";
  s.dispatchEvent(new Event("change"));
});
await sleep(2500);
np = await playing();
check("seeking a converted song", seconds(np.now!) >= 61 && seconds(np.now!) <= 66 && np.play === "❚❚", np);
check("its row is marked as playing", (await texts(".tl-row.playing > div")).includes("Converted Tune"));
await p.keyboard.press(" ");
await sleep(300);
check("Space pauses", (await playing()).play === "▶", await playing());

// A file the browser plays as it is, from a view of several songs: the rest queue up.
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);
await p.evaluate(() => {
  for (const li of document.querySelectorAll('.side li')) if (li.textContent === "Music") (li as HTMLElement).click();
});
await pick("genre", "Soundtrack");
await pick("artist", "All");
await p.waitForFunction(() => document.querySelectorAll(".tl-row:not(.loading)").length === 3, { timeout: 5000 }).catch(() => {});
await p.click(".tl-body");
await p.keyboard.press("Home");
await p.keyboard.press("Enter");
await p.waitForFunction(() => document.getElementById("np-title")!.textContent !== "Converted Tune" && document.getElementById("np-now")!.textContent !== "0:00", { timeout: 10000 }).catch(() => {});
np = await playing();
check("a direct song plays", !np.converted && np.play === "❚❚" && seconds(np.now!) >= 1, np);
await p.keyboard.press("q");
await sleep(800);
const queued = await texts("#queue-list .q-title");
check("the view is queued in order", queued.length === 3 && queued[0] === np.title, queued);
await p.keyboard.press("]");
await sleep(1500);
check("] plays the next song", (await playing()).title === queued[1], await playing());
await p.keyboard.press("]");
await sleep(1500);
await p.keyboard.down("Shift");
await p.keyboard.press("ArrowRight");
await p.keyboard.up("Shift");
await sleep(800);
check("Shift+→ skips ahead", seconds((await playing()).now!) >= 10, await playing());
await shot("playing");
await p.click("#np-saver");
await sleep(2000);
np = await playing();
check("data saver switches the song in place", np.converted && np.play === "❚❚" && seconds(np.now!) >= 11, np);
check("data saver is marked", (await text("#np-conv")) === "data saver");
await p.click("#np-saver");
await sleep(1500);

// After a reload: the same song, paused at the same place.
await p.keyboard.press(" ");
await sleep(500);
const before = await playing();
await p.reload({ waitUntil: "networkidle0" });
await sleep(800);
np = await playing();
check("a reload carries on from the same place", np.title === before.title && np.now === before.now && np.play === "▶", { before, np });
await p.keyboard.press("q");
await sleep(300);

// Libraries page.
await p.evaluate(() => (document.querySelector('[data-page="libraries"]') as HTMLElement).click());
await sleep(600);
const libs = await texts("#libraries tbody tr td:first-child");
check("libraries page lists both", libs.includes("Music") && libs.includes("Big"), libs);
await shot("libraries");

// Dark mode.
await p.emulateMediaFeatures([{ name: "prefers-color-scheme", value: "dark" }]);
await p.evaluate(() => (document.querySelector('.side li') as HTMLElement).click());
await sleep(800);
await shot("albums-dark");

await browser.close();
console.log(failed ? `${failed} check(s) failed` : "all checks passed");
Deno.exit(failed ? 1 : 0);
