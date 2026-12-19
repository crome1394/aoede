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
// Notes when each audio element ends and starts playing, to time the gap
// between songs (the player's elements are not in the page).
await p.evaluateOnNewDocument(() => {
  const w = window as any;
  w.__sound = [];
  const seen = new WeakSet();
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    if (!seen.has(this)) {
      seen.add(this);
      for (const type of ["ended", "playing"]) {
        this.addEventListener(type, () => w.__sound.push({ type, at: performance.now(), src: this.currentSrc }));
      }
    }
    return play.call(this);
  };
});
p.on("pageerror", (e) => { console.log("PAGEERROR:", e.message); failed++; });
p.on("console", (m) => {
  // Albums without a picture answer 404 by design.
  // 401s: the wrong code and password checks (others are logged below).
  // 409: a plan refused on purpose (a file would be overwritten).
  // 400: a library folder refused on purpose (inside another library).
  if ((m.type() === "error" || m.type() === "warning") && !/40[0149]/.test(m.text())) { console.log("CONSOLE:", m.text()); failed++; }
});
p.on("response", (r) => { if (r.status() === 401 && !/\/api\/(login|setup)$/.test(r.url())) console.log("401:", r.url()); });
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
// The info window opens on the details first in most checks below; the
// editor-first way (the default) is tried on its own.
await p.evaluate(() => localStorage.setItem("aoede.infoEdits", "off"));

// No password yet: only the welcome screen, which needs a setup code.
const PASSWORD = "a test password";
check("first visit asks for a password", (await text("#signin-title")) === "Welcome to Aoede" && await p.$eval(".top", (e) => getComputedStyle(e).display === "none"), await text("#signin-title"));
await p.type("#signin-code", "aaaa-bbbb-cccc");
await p.type("#signin-password", PASSWORD);
await p.type("#signin-again", PASSWORD);
await p.click("#signin-go");
await p.waitForFunction(() => document.getElementById("signin-error")!.textContent, { timeout: 5000 }).catch(() => {});
check("a wrong setup code is refused", /wrong or has run out/.test(await text("#signin-error")), await text("#signin-error"));
await shot("welcome");
await p.$eval("#signin-code", (i) => { (i as HTMLInputElement).value = ""; });
await p.type("#signin-code", Deno.env.get("AOEDE_SETUP_CODE")!);
await p.click("#signin-go");
await p.waitForFunction(() => /songs/.test(document.getElementById("count")!.textContent!), { timeout: 15000 }).catch(() => {});
check("the setup code sets the password and signs in", await p.$eval("#signin", (e) => (e as HTMLElement).hidden));
await p.waitForNetworkIdle({ idleTime: 500 });
// Long names must never widen the page or scroll it sideways.
const sideways = () => p.evaluate(() => ({
  page: document.documentElement.scrollWidth - innerWidth,
  left: document.documentElement.scrollLeft + document.body.scrollLeft,
}));

// The whole collection: 150,005 songs, only the visible rows in the page.
check("count shows every song", (await text("#count")).startsWith("150,009 songs"), await text("#count"));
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
check("songs without an artist sort last", last.includes("Untitled Warehouse Session"), last);
// Names guessed from the file name are marked.
await p.click(".tl-body");
const guessedCells = await p.$$eval(".tl-row .guessed", (cs) => cs.map((c) => c.textContent));
check("guessed names are marked", guessedCells.includes("Untitled Warehouse Session"), guessedCells);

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
check("albums of the Music library", names.includes("TRON: Legacy") && names.includes("Hits of 1985") && names.length === 6, names);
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
// Gapless: near its end the next song is ready, and starts as this one ends.
await p.evaluate(() => { (window as any).__sound.length = 0; });
const songBefore = (await playing()).title;
await p.evaluate(() => {
  const s = document.getElementById("np-seek") as HTMLInputElement;
  s.value = String(Number(s.max) - 3);
  s.dispatchEvent(new Event("change"));
});
await p.waitForFunction((t) => document.getElementById("np-title")!.textContent !== t, { timeout: 10000 }, songBefore).catch(() => {});
await sleep(500);
const handover = await p.evaluate(() => (window as any).__sound as { type: string; at: number; src: string }[]);
const ended = handover.find((e) => e.type === "ended");
const started = ended && handover.find((e) => e.type === "playing" && e.at >= ended.at - 50 && e.src !== ended.src);
const gap = ended && started ? Math.round(started.at - ended.at) : null;
console.log(`     (gap between songs: ${gap} ms)`);
check("the next song starts as the last ends (gapless)", (await playing()).title === queued[2] && gap != null && gap < 60, [await playing(), handover]);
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
// Space after clicking a button plays or pauses; it does not press the button again.
const beforeSpace = (await playing()).play;
await p.keyboard.press(" ");
await sleep(300);
check("Space after clicking a button", (await playing()).play !== beforeSpace && !(await p.$eval("#np-saver", (b) => b.classList.contains("on"))), await playing());
await p.keyboard.press(" ");
await sleep(300);
check("data saver switches off again", await p.evaluate(() => !JSON.parse(localStorage.getItem("aoede.player")!).saver && !document.getElementById("np-saver")!.classList.contains("on")), await p.evaluate(() => localStorage.getItem("aoede.player")));

// After a reload: the same song, paused at the same place.
if ((await playing()).play === "❚❚") await p.keyboard.press(" ");
await sleep(500);
const before = await playing();
await p.reload({ waitUntil: "networkidle0" });
await sleep(800);
np = await playing();
check("a reload carries on from the same place", np.title === before.title && np.now === before.now && np.play === "▶", { before, np });
await p.keyboard.press("q");
await sleep(300);

// Waveform: drawn on the seek bar once the server has measured the song.
await p.waitForFunction(() => {
  const c = document.getElementById("np-wave") as HTMLCanvasElement;
  const d = c.getContext("2d")!.getImageData(0, 0, c.width, c.height).data;
  // Bars with gaps between them, across the middle (the plain bar has none).
  const y = Math.floor(c.height / 2);
  let painted = 0, gaps = 0;
  for (let x = 0; x < c.width; x++) d[(y * c.width + x) * 4 + 3] > 0 ? painted++ : gaps++;
  return painted > c.width / 3 && gaps > c.width / 5;
}, { timeout: 15000 }).then(() => check("the seek bar shows a waveform", true)).catch(() => check("the seek bar shows a waveform", false));

// The wheel: over the seek bar it seeks, over the volume it changes the volume.
const posBefore = seconds((await playing()).now!);
const wheel = async (sel: string, dy: number) => {
  const box = (await p.$(sel))!.boundingBox();
  const b = (await box)!;
  await p.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
  await p.mouse.wheel({ deltaY: dy });
  await sleep(300);
};
await wheel(".np-wave", -100);
check("wheel up over the seek bar goes forward 5 s", seconds((await playing()).now!) - posBefore >= 4, { posBefore, now: (await playing()).now });
await wheel("#np-volume", 100);
await wheel("#np-volume", 100);
check("wheel down over the volume lowers it", await p.$eval("#np-volume", (v) => (v as HTMLInputElement).value) === "0.9");
await p.keyboard.press("m");
check("M mutes", await p.$eval("#np-mute", (b) => b.textContent) === "🔇");
await p.keyboard.press("m");
check("M again unmutes", await p.$eval("#np-mute", (b) => b.textContent) === "🔊", await p.$eval("#np-mute", (b) => b.textContent));
await wheel("#np-volume", -100);
await wheel("#np-volume", -100);

// Windows keep one size whichever tab is open.
await p.keyboard.press(",");
await sleep(200);
const sizes = [];
for (const tab of ["appearance", "player", "network"]) {
  await p.evaluate((t) => (document.querySelector(`#settings [data-tab="${t}"]`) as HTMLElement).click(), tab);
  sizes.push(await p.$eval("#settings", (d) => `${d.getBoundingClientRect().width}x${d.getBoundingClientRect().height}`));
}
check("settings keeps its size across tabs", sizes.every((x) => x === sizes[0]), sizes);
await p.evaluate(() => [...document.querySelectorAll("#set-seekbar .chip")].find((c) => c.textContent === "Plain bar")!.dispatchEvent(new MouseEvent("click")));
check("plain seek bar", await p.$eval(".np-wave", (w) => w.classList.contains("plain")));
await p.evaluate(() => [...document.querySelectorAll("#set-seekbar .chip")].find((c) => c.textContent === "Waveform")!.dispatchEvent(new MouseEvent("click")));
await p.evaluate(() => (document.querySelector('#settings [data-tab="editing"]') as HTMLElement).click());
await p.waitForFunction(() => (document.getElementById("set-keep-originals") as HTMLInputElement).checked, { timeout: 5000 }).catch(() => {});
check("keeping originals is on to start with", await p.$eval("#set-keep-originals", (b) => (b as HTMLInputElement).checked && !(b as HTMLInputElement).disabled));
await p.click("#set-keep-originals");
await p.waitForFunction(() => /no longer kept/.test(document.getElementById("set-keep-msg")!.textContent!), { timeout: 5000 }).catch(() => {});
check("an admin can switch it off", /no longer kept/.test(await text("#set-keep-msg")) && (await p.evaluate(async () => (await (await fetch("api/settings/tags")).json()).keep_originals)) === false);
await p.click("#set-keep-originals");
await p.waitForFunction(() => /are kept/.test(document.getElementById("set-keep-msg")!.textContent!), { timeout: 5000 }).catch(() => {});
await p.evaluate(() => (document.querySelector('#settings [data-tab="appearance"]') as HTMLElement).click());
await p.keyboard.press("Escape");

// Info: the selected song's tags and file; Page Down steps to the next one.
await p.click(".tl-body");
await p.keyboard.press("Home");
await p.keyboard.press("i");
await p.waitForFunction(() => !document.getElementById("info")!.classList.contains("loading"), { timeout: 5000 }).catch(() => {});
const first = await text("#info-title");
check("I opens the selected song's info", first.startsWith("A song with a title long"), first);
await p.evaluate(() => (document.querySelector('#info [data-tab="file"]') as HTMLElement).click());
const fileFields = await p.$$eval("#info-file .field", (fs) => Object.fromEntries(fs.map((f) => [f.querySelector("span")!.textContent, (f.querySelector("input, textarea") as HTMLInputElement).value])));
check("the file tab shows location, name and codec", fileFields["Location"]?.endsWith("/Long/01.mp3") && fileFields["File name"] === "01.mp3" && fileFields["Codec"]?.startsWith("mp3"), fileFields);
await shot("info-file");
check("the file's path shows along the bottom", (await text("#info-path")).endsWith("/Long/01.mp3"), await text("#info-path"));
await p.browserContext().overridePermissions(new URL(p.url()).origin, ["clipboard-read", "clipboard-write", "clipboard-sanitized-write"]).catch(() => {});
await p.click("#info-path-copy");
await sleep(200);
const copied = await p.evaluate(() => navigator.clipboard.readText()).catch((e) => String(e));
check("Copy name beside it puts the file's name on the clipboard", copied === "01.mp3" && (await text("#info-path-copy")) === "Copied", copied);
// Moved by its heading; opened again, it stays where it was put.
const infoBox = () => p.$eval("#info", (d) => { const r = d.getBoundingClientRect(); return { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width) }; });
const infoBefore = await infoBox();
const head = await p.$eval("#info .dialog-head", (h) => { const r = h.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + 20 }; });
await p.mouse.move(head.x, head.y);
await p.mouse.down();
await p.mouse.move(head.x - 150, head.y + 40, { steps: 5 });
await p.mouse.up();
const moved = await infoBox();
check("the info window moves when its heading is dragged", moved.x === infoBefore.x - 150 && moved.y === infoBefore.y + 40 && moved.w === infoBefore.w, { infoBefore, moved });
await p.keyboard.press("Escape");
await p.keyboard.press("i");
await p.waitForSelector("#info[open]");
await sleep(100);
check("and opens where it was put", JSON.stringify(await infoBox()) === JSON.stringify(moved), await infoBox());
const headNow = await p.$eval("#info .dialog-head", (h) => { const r = h.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + 20 }; });
await p.mouse.click(headNow.x, headNow.y, { clickCount: 2 });
check("a double-click puts it back", JSON.stringify(await infoBox()) === JSON.stringify(infoBefore), await infoBox());
const infoSizes = [];
for (const tab of ["details", "artwork", "sorting", "file"]) {
  await p.evaluate((t) => (document.querySelector(`#info [data-tab="${t}"]`) as HTMLElement).click(), tab);
  infoSizes.push(await p.$eval("#info", (d) => `${d.getBoundingClientRect().width}x${d.getBoundingClientRect().height}`));
}
check("info keeps its size across tabs", infoSizes.every((x) => x === infoSizes[0]), infoSizes);

// Editing the details: shown as a plan, written into the file with the
// original kept in the trash, then undone.
const infoTitle = await text("#info-title");
check("Edit details is offered to an admin", await p.$eval("#info-edit", (b) => !(b as HTMLElement).hidden));
await p.click("#info-edit");
await p.waitForSelector("#info-details form.info-edit", { timeout: 5000 });
const setField = (key: string, value: string) => p.$eval(`#info-details [data-field="${key}"]`, (i, v) => { (i as HTMLInputElement).value = v as string; }, value);
await setField("title", "Edited Title");
await setField("year", "1999");
await shot("edit-form");
await p.click('#info-actions button[type="submit"]');
await p.waitForSelector("#plan[open]", { timeout: 5000 });
await p.waitForFunction(() => document.getElementById("plan-steps")!.textContent!.includes("Edited Title"), { timeout: 5000 }).catch(() => {});
const planned = await text("#plan-steps");
check("the edit is shown before anything is written", planned.includes(`Title: “${infoTitle}” → “Edited Title”`) && planned.includes("Year: (none) → 1999"), planned);
check("and says the originals are kept", /kept in the library’s \.aoede-trash/.test(await text("#plan-text")), await text("#plan-text"));
await shot("edit-plan");
await p.click("#plan-ok");
await p.waitForFunction(() => /Wrote the new details into 1 file/.test(document.getElementById("plan-text")!.textContent!), { timeout: 15000 }).catch(() => {});
check("the details are written", /Wrote the new details into 1 file/.test(await text("#plan-text")), await text("#plan-text"));
await p.click("#plan-cancel");
// Saved: the window closes, the song is chosen in the list, in view.
await p.waitForFunction(() => !(document.getElementById("info") as HTMLDialogElement).open, { timeout: 5000 }).catch(() => {});
await p.waitForFunction(() => document.querySelector(".tl-row.sel")?.textContent?.includes("Edited Title"), { timeout: 8000 }).catch(() => {});
const chosenRow = await p.evaluate(() => { const r = document.querySelector(".tl-row.sel"); const b = document.querySelector(".tl-body")!.getBoundingClientRect(); const rr = r?.getBoundingClientRect(); return { text: r?.textContent ?? "", inView: !!rr && rr.top >= b.top && rr.bottom <= b.bottom, focused: document.activeElement?.classList.contains("tl-body") }; });
check("after saving, the song is chosen in the list, in view, to check", !(await p.$eval("#info", (d) => (d as HTMLDialogElement).open)) && chosenRow.text.includes("Edited Title") && chosenRow.inView && chosenRow.focused, chosenRow);
check("with Undo in the play bar", /Saved to 1 file/.test(await text("#np-toast")), await text("#np-toast"));
const trash = [...Deno.readDirSync(`${OUT}/music/.aoede-trash`)].map((e) => e.name);
check("the original is kept in the trash", trash.some((n) => n.startsWith("plan-")) && Deno.statSync(`${OUT}/music/.aoede-trash/${trash.find((n) => n.startsWith("plan-"))}/Long/01.mp3`).isFile, trash);
await shot("edit-saved");
await p.evaluate(() => ([...document.querySelectorAll("#np-toast button")].find((b) => b.textContent === "Undo…") as HTMLElement).click());
await p.waitForFunction((t) => document.getElementById("plan-steps")!.textContent!.includes(`“Edited Title” → “${t}”`), { timeout: 5000 }, infoTitle).catch(() => {});
check("undo shows what goes back", (await text("#plan-steps")).includes(`Title: “Edited Title” → “${infoTitle}”`), await text("#plan-steps"));
await p.click("#plan-ok");
await p.waitForFunction(() => /Put back the details of 1 file/.test(document.getElementById("plan-text")!.textContent!), { timeout: 15000 }).catch(() => {});
await p.click("#plan-cancel");
await p.waitForFunction((t) => document.querySelector(".tl-row.sel")?.textContent?.includes(t), { timeout: 8000 }, infoTitle).catch(() => {});
check("undo puts the old title back", (await p.evaluate(() => document.querySelector(".tl-row.sel")?.textContent ?? "")).includes(infoTitle), await p.evaluate(() => document.querySelector(".tl-row.sel")?.textContent));
await p.keyboard.press("i");
await p.waitForFunction((t) => document.getElementById("info-title")!.textContent === t, { timeout: 5000 }, infoTitle).catch(() => {});
await p.evaluate(() => (document.querySelector('#info [data-tab="file"]') as HTMLElement).click());
await p.keyboard.press("PageDown");
await p.waitForFunction((t) => document.getElementById("info-title")!.textContent !== t, { timeout: 5000 }, first).catch(() => {});
check("Page Down steps to the next song", (await text("#info-title")) === "Overture", await text("#info-title"));
await p.evaluate(() => (document.querySelector('#info [data-tab="details"]') as HTMLElement).click());
await shot("info-details");
await p.keyboard.press("Escape");

// The whole album: a changed artist goes to every song of the album, the
// title to this song only (as in the report: "Beatles, The" → "The Beatles").
await pick("genre", "All");
await p.focus("#q");
await p.keyboard.type("crazy for you");
await p.waitForFunction(() => document.getElementById("count")!.textContent!.startsWith("1 song,"), { timeout: 5000 }).catch(() => {});
await p.click(".tl-row:not(.loading)");
await p.keyboard.press("i");
await p.waitForFunction(() => !document.getElementById("info")!.classList.contains("loading") && !(document.getElementById("info-edit") as HTMLElement).hidden, { timeout: 5000 }).catch(() => {});
await p.click("#info-edit");
await p.waitForFunction(() => /all 2 songs of/.test(document.getElementById("info-whole-text")?.textContent ?? ""), { timeout: 5000 }).catch(() => {});
check("the album box counts the album's songs", /Apply my changes to all 2 songs of “Hits of 1985/.test(await text("#info-whole-text")), await text("#info-whole-text"));
const typeInto = async (key: string, value: string) => {
  await p.click(`#info-details [data-field="${key}"]`, { clickCount: 3 });
  await p.keyboard.type(value);
};
await typeInto("artist", "Various");
await typeInto("title", "Crazy For You (Single)");
await p.click("#info-whole");
await p.click('#info-actions button[type="submit"]');
await p.waitForSelector("#plan[open]", { timeout: 5000 });
await p.waitForFunction(() => document.querySelectorAll("#plan-steps li").length === 2, { timeout: 5000 }).catch(() => {});
const albumSteps = await p.$$eval("#plan-steps li", (ls) => ls.map((l) => l.textContent!));
check("a changed artist goes to the whole album, the title to this song", albumSteps.length === 2
  && albumSteps.some((l) => l.includes("Hits/01.mp3") && l.includes("→ “Various”") && !l.includes("Title"))
  && albumSteps.some((l) => l.includes("Hits/02.mp3") && l.includes("→ “Various”") && l.includes("→ “Crazy For You (Single)”")), albumSteps);
await p.click("#plan-cancel");
await p.keyboard.press("Escape");
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);

// Look up: the album on (a stand-in for) MusicBrainz, the exact match
// first; only missing details are filled in unless asked; written, then
// undone.
await p.focus("#q");
await p.keyboard.type("crazy for you");
await p.waitForFunction(() => document.getElementById("count")!.textContent!.startsWith("1 song,"), { timeout: 5000 }).catch(() => {});
await p.click(".tl-row:not(.loading)");
await p.keyboard.press("i");
await p.waitForFunction(() => !(document.getElementById("info-lookup") as HTMLElement).hidden, { timeout: 5000 }).catch(() => {});
await p.click("#info-lookup");
await p.waitForFunction(() => document.querySelector("#lookup-msg.busy .spinner") && /Searching MusicBrainz/.test(document.getElementById("lookup-msg")!.textContent!), { timeout: 3000 }).catch(() => {});
check("a search shows it is searching, with a spinner", /Searching MusicBrainz/.test(await text("#lookup-msg")) && (await text("#lookup-go")) === "Searching…", await text("#lookup-msg"));
await shot("lookup-searching");
await p.waitForFunction(() => document.querySelectorAll("#lookup-results li").length === 2, { timeout: 15000 }).catch(() => {});
const releases = await p.$$eval("#lookup-results li", (ls) => ls.map((l) => l.textContent!));
check("the lookup lists the exact match first", releases.length === 2 && releases[0].includes("Hits of 1985 — Various Artists") && releases[0].includes("✓ All 2 tracks match") && releases[1].includes("Deluxe"), releases);
await shot("lookup-results");
// The info window under it can still be used; Esc closes only Look up.
await p.evaluate(() => (document.querySelector('#info [data-tab="file"]') as HTMLElement).click());
check("the info window under Look up can still be used", await p.$eval('#info [data-tab="file"]', (t) => t.getAttribute("aria-selected") === "true") && await p.$eval("#lookup", (d) => (d as HTMLDialogElement).open), "");
await p.evaluate(() => (document.querySelector('#info [data-tab="details"]') as HTMLElement).click());
await p.focus("#lookup-album");
await p.keyboard.press("Escape");
check("Esc closes Look up, not the info window", !(await p.$eval("#lookup", (d) => (d as HTMLDialogElement).open)) && await p.$eval("#info", (d) => (d as HTMLDialogElement).open), "");
await p.click("#info-lookup");
await p.waitForFunction(() => document.querySelectorAll("#lookup-results li").length === 2, { timeout: 15000 }).catch(() => {});
// Only the artist: found by the songs' titles.
await p.$eval("#lookup-album", (i) => { (i as HTMLInputElement).value = ""; });
await p.click("#lookup-go");
await p.waitForFunction(() => /these songs by Various Artists/.test(document.getElementById("lookup-msg")!.textContent!), { timeout: 3000 }).catch(() => {});
check("searching by the artist alone says so", /Searching MusicBrainz for these songs by Various Artists/.test(await text("#lookup-msg")), await text("#lookup-msg"));
await p.waitForFunction(() => document.querySelectorAll("#lookup-results li").length === 2, { timeout: 15000 }).catch(() => {});
const byArtist = await p.$$eval("#lookup-results li", (ls) => ls.map((l) => l.textContent!));
check("and finds the release holding the songs, closest first", byArtist.length === 2 && byArtist[0].includes("✓ All 2 tracks match"), byArtist);
// By a song's title alone.
await p.$eval("#lookup-artist", (i) => { (i as HTMLInputElement).value = ""; });
await p.type("#lookup-song", "Crazy for You");
await p.click("#lookup-go");
await p.waitForFunction(() => /Searching MusicBrainz for “Crazy for You”/.test(document.getElementById("lookup-msg")!.textContent!), { timeout: 3000 }).catch(() => {});
check("searching by a song's title says so", /for “Crazy for You”/.test(await text("#lookup-msg")), await text("#lookup-msg"));
await p.waitForFunction(() => document.querySelectorAll("#lookup-results li").length === 2, { timeout: 15000 }).catch(() => {});
const bySong = await p.$$eval("#lookup-results li", (ls) => ls.map((l) => l.textContent!));
check("and lists the releases it is on, the matching one first", bySong.length === 2 && bySong[0].includes("✓ All 2 tracks match"), bySong);
await p.click("#lookup-results li button");
await p.waitForSelector("#lookup-compare:not([hidden])", { timeout: 5000 });
const lookupRows = () => p.$$eval("#lookup-rows tr", (rs) => rs.map((r) => r.textContent!));
let filled = await lookupRows();
check("by default only missing details are filled in", filled.length === 2 && filled.every((r) => r.includes("Album artist: (none) → “Various Artists”") && r.includes("5 MusicBrainz IDs added") && !r.includes("Title:") && !r.includes("Year:")), filled);
await p.select('#lookup-fields select[data-group="title"]', "replace");
filled = await lookupRows();
check("Replace uses the release's titles", filled.some((r) => r.includes("Title: “Crazy For You” → “Crazy for You”")), filled);
check("and says how many files", /Would write to 2 files/.test(await text("#lookup-summary")), await text("#lookup-summary"));
const genreChoices = await p.$$eval('#lookup-fields select[aria-label="Which genre"] option', (os) => os.map((o) => o.textContent));
check("the release's genres are offered, most votes first, as tags write them", JSON.stringify(genreChoices) === '["Pop","Synth-Pop"]', genreChoices);
await p.select('#lookup-fields select[data-group="genre"]', "replace");
await p.select('#lookup-fields select[aria-label="Which genre"]', "Synth-Pop");
filled = await lookupRows();
check("Replace with the chosen genre", filled.length === 2 && filled.every((r) => r.includes("Genre: “Pop” → “Synth-Pop”")), filled);
await p.select('#lookup-fields select[data-group="genre"]', "empty");
filled = await lookupRows();
check("by default a genre already there stays", filled.every((r) => !r.includes("Genre:")), filled);
await shot("lookup-compare");
await p.click("#lookup-write");
await p.waitForSelector("#plan[open]", { timeout: 5000 });
await p.waitForFunction(() => document.querySelectorAll("#plan-steps li").length === 2, { timeout: 5000 }).catch(() => {});
await p.click("#plan-ok");
await p.waitForFunction(() => /Wrote the details into 2 files/.test(document.getElementById("plan-text")!.textContent!), { timeout: 15000 }).catch(() => {});
check("the release's details are written", /Wrote the details into 2 files/.test(await text("#plan-text")), await text("#plan-text"));
await p.click("#plan-cancel");
await p.waitForFunction(() => document.getElementById("info-title")!.textContent === "Crazy for You", { timeout: 5000 }).catch(() => {});
check("the info window shows them, with Undo", (await text("#info-title")) === "Crazy for You" && /Saved to 2 files/.test(await text("#info-note")), `${await text("#info-title")} / ${await text("#info-note")}`);
await p.evaluate(() => ([...document.querySelectorAll("#info-note button")].find((b) => b.textContent === "Undo…") as HTMLElement).click());
await p.waitForFunction(() => document.querySelectorAll("#plan-steps li").length === 2 && /Put back/.test(document.getElementById("plan-title")!.textContent!), { timeout: 5000 }).catch(() => {});
await p.click("#plan-ok");
await p.waitForFunction(() => /Put back the details of 2 files/.test(document.getElementById("plan-text")!.textContent!), { timeout: 15000 }).catch(() => {});
await p.click("#plan-cancel");
await p.waitForFunction(() => document.getElementById("info-title")!.textContent === "Crazy For You", { timeout: 5000 }).catch(() => {});
check("undone: the songs' own details are back", (await text("#info-title")) === "Crazy For You", await text("#info-title"));
await p.keyboard.press("Escape");
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);

// Choosing several songs: Shift-click a run, Ctrl-click one more, and
// edit them together (only the changed field, into every one).
await pick("genre", "All");
await p.focus("#q");
await p.keyboard.type("tron");
await p.waitForFunction(() => document.getElementById("count")!.textContent!.startsWith("2 songs,"), { timeout: 5000 }).catch(() => {});
await p.keyboard.press("Escape");
const rowsNow = () => p.$$eval(".tl-row:not(.loading)", (rs) => rs.map((r) => ({ sel: r.classList.contains("sel"), text: r.textContent! })));
await p.click(".tl-row:not(.loading):nth-child(1)");
await p.keyboard.down("Shift");
await p.click(".tl-row:not(.loading):nth-child(2)");
await p.keyboard.up("Shift");
let chosenRows = await rowsNow();
check("Shift-click chooses a run of songs", chosenRows.length === 2 && chosenRows.every((r) => r.sel), chosenRows);
await p.keyboard.down("Control");
await p.click(".tl-row:not(.loading):nth-child(2)");
await p.keyboard.up("Control");
chosenRows = await rowsNow();
check("Ctrl-click takes one out again", chosenRows[0].sel && !chosenRows[1].sel, chosenRows);
await p.keyboard.down("Shift");
await p.keyboard.press("ArrowUp");
await p.keyboard.up("Shift");
chosenRows = await rowsNow();
check("Shift+↑ chooses the run again", chosenRows.every((r) => r.sel), chosenRows);
await p.keyboard.press("i");
await p.waitForSelector("#multi[open]", { timeout: 5000 });
await p.waitForSelector('#multi-form [data-field="artist"]', { timeout: 5000 });
const multiFields = await p.$$eval("#multi-form input[data-field]", (is) => Object.fromEntries(is.map((i) => [(i as HTMLInputElement).dataset.field, (i as HTMLInputElement).value || (i as HTMLInputElement).placeholder])));
check("I with two chosen edits them together, showing what they share", (await text("#multi-title")) === "Edit 2 songs" && multiFields.artist === "Daft Punk" && multiFields.year === "2010" && multiFields.disc_no === "Mixed", multiFields);
await shot("multi-edit");
const discRow = await p.$$eval("#multi-form .field", (fs) => fs.map((f) => f.querySelector(":scope > span")!.textContent + ":" + [...f.querySelectorAll("input")].map((i) => (i as HTMLInputElement).dataset.field ?? "own").join(",")));
check("Track and Disc read “… of …”, side by side, as in one song's editor", discRow.includes("Track:own,track_total") && discRow.includes("Disc:disc_no,disc_total"), discRow);
const multiGenre = await p.$eval('#multi-form [data-field="genre"] select', (s) => ({ value: (s as HTMLSelectElement).selectedOptions[0].textContent, all: [...(s as HTMLSelectElement).options].map((o) => o.textContent) }));
check("the genre is a box of the library's genres, each once", multiGenre.value === "Soundtrack" && multiGenre.all.includes("Pop") && multiGenre.all.includes("Rock") && multiGenre.all.at(-1) === "New genre…" && new Set(multiGenre.all).size === multiGenre.all.length, multiGenre);
await p.click('#multi-form [data-field="composer"]');
await p.keyboard.type("Joseph Trapanese");
await p.click("#multi-save");
await p.waitForSelector("#plan[open]", { timeout: 5000 });
await p.waitForFunction(() => document.querySelectorAll("#plan-steps li").length === 2, { timeout: 5000 }).catch(() => {});
const multiSteps = await p.$$eval("#plan-steps li", (ls) => ls.map((l) => l.textContent!));
check("only the changed field goes into both songs", multiSteps.length === 2 && multiSteps.every((l) => /Composer: \(none\) → “Joseph Trapanese”$/.test(l)), multiSteps);
await p.click("#plan-cancel");
await p.keyboard.press("Escape");
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);
await p.click(".tl-row:not(.loading)");

// Guessed: only the songs with names guessed from their file names.
await pick("genre", "All");
await p.click("#toggle-guessed");
await p.waitForFunction(() => /with guessed names/.test(document.getElementById("count")!.textContent!), { timeout: 5000 }).catch(() => {});
const guessedRows = await p.$$eval(".tl-row:not(.loading)", (rs) => rs.map((r) => r.querySelector(".guessed") != null));
check("Guessed shows only songs with guessed names", /^2 songs with guessed names/.test(await text("#count")) && guessedRows.length === 2 && guessedRows.every(Boolean), `${await text("#count")} ${guessedRows}`);
await shot("guessed-only");
await p.keyboard.press("g");
await p.waitForFunction(() => !/guessed/.test(document.getElementById("count")!.textContent!), { timeout: 5000 }).catch(() => {});
check("G shows every song again", !/guessed/.test(await text("#count")) && !(await p.$eval("#toggle-guessed", (b) => b.classList.contains("on"))), await text("#count"));

// A song without tags: the editor offers the names guessed from its file
// name, marked, and leaves fields with no guess empty.
await p.focus("#q");
await p.keyboard.type("scorch");
await p.waitForFunction(() => document.getElementById("count")!.textContent!.startsWith("1 song,"), { timeout: 5000 }).catch(() => {});
check("search finds the untagged mix", (await text("#count")).startsWith("1 song,"), `${await text("#count")} / view ${await p.evaluate(() => document.querySelector(".views [aria-selected=true]")?.textContent)} / ${await p.$eval("#q", (q) => (q as HTMLInputElement).value)}`);
await p.click(".tl-row:not(.loading)");
await p.keyboard.press("i");
await p.waitForFunction(() => !document.getElementById("info")!.classList.contains("loading") && !(document.getElementById("info-edit") as HTMLElement).hidden, { timeout: 5000 }).catch(() => {});
await p.click("#info-edit");
await p.waitForSelector("#info-details form.info-edit", { timeout: 5000 });
const guessedInputs = await p.$$eval("#info-details form.info-edit input[data-field]", (is) => Object.fromEntries(is.map((i) => [(i as HTMLInputElement).dataset.field, `${(i as HTMLInputElement).value}${i.classList.contains("guessed") ? " (guessed)" : ""}`])));
check("the editor offers guessed names for empty tags", guessedInputs.title === "The best of Forever Hardcore part 1 (guessed)" && guessedInputs.artist === "DJ Scorch (guessed)" && guessedInputs.composer === "" && (guessedInputs.genre ?? "") === "", guessedInputs);
await shot("edit-guessed");
// A new genre typed in another case is the library's own spelling.
await p.waitForSelector('#info-details [data-field="genre"] select', { timeout: 5000 });
await p.select('#info-details [data-field="genre"] select', "\u0000new");
await p.waitForFunction(() => document.activeElement?.matches('#info-details [data-field="genre"] input'), { timeout: 2000 }).catch(() => {});
await p.keyboard.type("pop");
const typedGenre = await p.$eval('#info-details [data-field="genre"]', (b) => (b as unknown as { value: string }).value);
check("New genre… typed as “pop” is saved as the library's “Pop”", typedGenre === "Pop", typedGenre);
await shot("edit-genre");
await p.keyboard.press("Escape");
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);

// Settings: colors and the play bar's place, kept after a reload.
await p.keyboard.press(",");
await sleep(300);
check(", opens settings", await p.$eval("#settings", (d) => (d as HTMLDialogElement).open));
const accent = () => p.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--accent").trim());
await p.evaluate(() => [...document.querySelectorAll("#set-mode .chip")].find((c) => c.textContent === "Dark")!.dispatchEvent(new MouseEvent("click")));
await p.evaluate(() => [...document.querySelectorAll("#set-palette .chip")].find((c) => c.textContent === "Nord")!.dispatchEvent(new MouseEvent("click")));
check("Nord dark colors", (await accent()) === "#88c0d0", await accent());
await shot("settings");
// Network tab: how this browser connects, a speed check, the port.
await p.evaluate(() => (document.querySelector('#settings [data-tab="network"]') as HTMLElement).click());
await p.waitForFunction(() => document.querySelectorAll("#net-you dd").length > 0, { timeout: 5000 }).catch(() => {});
const you = await p.$$eval("#net-you dd", (d) => d.map((x) => x.textContent));
check("network tab shows this connection", you[0] === "127.0.0.1" && you[3] === "No, directly", you);
check("network tab shows the port", await p.$eval("#net-port", (i) => (i as HTMLInputElement).value) === "3951");
await p.click("#net-check");
await p.waitForFunction(() => /Mbit\/s/.test(document.getElementById("net-speed")!.textContent!), { timeout: 15000 }).catch(() => {});
check("speed check", /Mbit\/s, \d+ ms: /.test(await text("#net-speed")), await text("#net-speed"));
// A port change: both open; finishing waits for a connection on the new one.
await p.$eval("#net-port", (i) => { (i as HTMLInputElement).value = "3952"; });
await p.click("#net-port-change");
await p.waitForFunction(() => !document.getElementById("net-change")!.hidden, { timeout: 5000 }).catch(() => {});
check("port change starts, finish waits", await p.$eval("#net-finish", (b) => (b as HTMLButtonElement).disabled), await text("#net-arrived"));
const both = await p.evaluate(async () => (await (await fetch("api/network")).json()).open.map((o: { port: number }) => o.port));
check("both ports open during a change", JSON.stringify(both) === "[3951,3952]", both);
await shot("settings-network");
await p.click("#net-cancel");
await sleep(500);
check("a change can be called off", await p.$eval("#net-change", (d) => (d as HTMLElement).hidden));

await p.evaluate(() => (document.querySelector('#settings [data-tab="player"]') as HTMLElement).click());
await p.evaluate(() => [...document.querySelectorAll("#set-bar .chip")].find((c) => c.textContent === "Top")!.dispatchEvent(new MouseEvent("click")));
await p.keyboard.press("Escape");
await p.reload({ waitUntil: "networkidle0" });
await sleep(800);
const where = await p.evaluate(() => ({ bar: document.getElementById("player")!.getBoundingClientRect().top, shell: document.querySelector(".shell")!.getBoundingClientRect().top }));
check("the play bar can sit at the top", where.bar < where.shell, where);
check("colors kept after a reload", (await accent()) === "#88c0d0", await accent());
await shot("bar-top-nord");
await p.evaluate(() => { localStorage.setItem("aoede.look", JSON.stringify({ palette: "liquid_glass", mode: "dark", bar: "bottom" })); (window as any).AoedeLook.apply(); });
await sleep(300);
check("a glass palette", await p.evaluate(() => document.documentElement.classList.contains("glass")));
await shot("glass");
await p.evaluate(() => { localStorage.removeItem("aoede.look"); (window as any).AoedeLook.apply(); });

// Rating and loving: keys on the selected song, clicks in the list, the
// player's heart; and a play counted once a short song has played through.
await p.focus("#q");
await p.keyboard.press("Escape");
await p.evaluate(() => { for (const li of document.querySelectorAll('.side li')) if (li.textContent === "Music") (li as HTMLElement).click(); });
await sleep(500);
await p.keyboard.press("/");
await p.keyboard.type("cutting off");
await sleep(800);
await p.keyboard.press("Enter");
await p.keyboard.press("4");
await p.keyboard.press("l");
await sleep(600);
const marked = await p.$eval(".tl-row.sel", (row) => ({ love: row.querySelector(".love")!.classList.contains("on"), stars: row.querySelectorAll(".rating span:not(.off)").length }));
check("4 rates and L loves the selected song", marked.love && marked.stars === 4, marked);
await p.evaluate(() => (document.querySelectorAll(".tl-row.sel .rating span")[1] as HTMLElement).click());
await sleep(500);
check("clicking a star rates", await p.$eval(".tl-row.sel", (row) => row.querySelectorAll(".rating span:not(.off)").length) === 2);
await p.keyboard.press("Enter");
await sleep(800);
check("the player shows it loved", await p.$eval("#np-love", (b) => b.classList.contains("on")));
await p.click("#np-love");
await sleep(500);
check("unloving in the player updates the list", !(await p.$eval(".tl-row.sel .love", (e) => e.classList.contains("on"))));
await p.waitForFunction(() => document.querySelector(".tl-row.sel")?.textContent?.includes("1"), { timeout: 12000 }).catch(() => {});
const plays = await p.$eval(".tl-row.sel", (row) => [...row.children].map((c) => c.textContent));
check("a song played through counts once", plays.includes("1"), plays);
await p.keyboard.press("i");
await sleep(800);
const fields = await p.$$eval("#info-details .field", (fs) => fs.map((f) => f.textContent + ((f.querySelector("input") as HTMLInputElement)?.value ?? "")));
check("info shows plays and rating", fields.some((f) => f === "Plays1") && await p.$$eval("#info-details .info-rating button:not(.off)", (b) => b.length) === 2, fields);
await shot("info-yours");
await p.keyboard.press("Escape");

// Account: this browser listed, the log has the sign-in; signing out, wrong
// password, and back in.
await p.keyboard.press(",");
await p.evaluate(() => (document.querySelector('#settings [data-tab="account"]') as HTMLElement).click());
await p.waitForFunction(() => document.querySelectorAll("#acct-sessions li").length > 0, { timeout: 5000 }).catch(() => {});
check("account lists this browser", (await text("#acct-sessions")).includes("(this browser)"), await text("#acct-sessions"));
const log = await texts("#acct-activity li");
check("activity log", log.some((l) => l.includes("Password set")) && log.some((l) => l.includes("Wrong setup code")), log);
await shot("settings-account");
await p.click("#acct-signout");
await p.waitForFunction(() => !document.getElementById("signin")!.hidden, { timeout: 10000 }).catch(() => {});
check("signed out", (await text("#signin-title")) === "Sign in to Aoede");
const locked = await p.evaluate(async () => (await fetch("api/tracks")).status);
check("the API is closed after signing out", locked === 401, locked);
await p.type("#signin-password", "not the password");
await p.click("#signin-go");
await p.waitForFunction(() => document.getElementById("signin-error")!.textContent, { timeout: 5000 }).catch(() => {});
check("a wrong password is refused", (await text("#signin-error")) === "That is not the password.", await text("#signin-error"));
await p.$eval("#signin-password", (i) => { (i as HTMLInputElement).value = ""; });
await p.type("#signin-password", PASSWORD);
await p.click("#signin-go");
await p.waitForFunction(() => /song/.test(document.getElementById("count")!.textContent!), { timeout: 15000 }).catch(() => {});
check("signed in again", await p.$eval("#signin", (e) => (e as HTMLElement).hidden));
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);

// Columns resize by dragging a heading's edge, and keep their size.
await p.waitForNetworkIdle({ idleTime: 500, timeout: 20000 }).catch(() => {});
const titleHead = await p.$$eval(".tl-head > div", (cs) => cs.findIndex((c) => c.textContent!.startsWith("Title")));
const grip = await p.$$(".tl-head > div .grip");
const gb = (await grip[titleHead].boundingBox())!;
const colBefore = await p.$$eval(".tl-head > div", (cs, i) => cs[i].getBoundingClientRect().width, titleHead);
await p.mouse.move(gb.x + gb.width / 2, gb.y + gb.height / 2);
await p.mouse.down();
await p.mouse.move(gb.x - 120, gb.y + gb.height / 2, { steps: 5 });
await p.mouse.up();
await sleep(300);
const colAfter = await p.$$eval(".tl-head > div", (cs, i) => cs[i].getBoundingClientRect().width, titleHead);
const rowCell = await p.$$eval(".tl-row:not([hidden])", (rs, i) => rs[0].children[i].getBoundingClientRect().width, titleHead);
check("a column resizes by dragging", Math.abs(colAfter - (colBefore - 120)) < 6 && Math.abs(rowCell - colAfter) < 2, { colBefore, colAfter, rowCell });
check("the width is kept", await p.evaluate(() => Object.keys(JSON.parse(localStorage.getItem("aoede.ui")!).widths ?? {}).includes("title")));
// Wider than the window: the headings scroll sideways with the rows.
const gb2 = (await (await p.$$(".tl-head > div .grip"))[titleHead].boundingBox())!;
await p.mouse.move(gb2.x + gb2.width / 2, gb2.y + gb2.height / 2);
await p.mouse.down();
await p.mouse.move(gb2.x + 1500, gb2.y + gb2.height / 2, { steps: 5 });
await p.mouse.up();
await sleep(300);
const headSync = await p.evaluate(() => {
  const body = document.querySelector(".tl-body") as HTMLElement;
  body.scrollLeft = body.scrollWidth;
  body.dispatchEvent(new Event("scroll"));
  const last = (el: Element) => el.lastElementChild!.getBoundingClientRect();
  const row = document.querySelector(".tl-row:not([hidden])")!;
  return { scrolled: body.scrollLeft, head: last(document.querySelector(".tl-head")!).left, row: last(row).left };
});
check("the headings scroll sideways with the rows", headSync.scrolled > 500 && Math.abs(headSync.head - headSync.row) < 2, headSync);
await p.evaluate(() => { (document.querySelector(".tl-body") as HTMLElement).scrollLeft = 0; });
await p.$$eval(".tl-head > div .grip", (gs, i) => gs[i].dispatchEvent(new MouseEvent("dblclick", { bubbles: true })), titleHead);
check("double-click gives the usual width back", await p.evaluate(() => !("title" in (JSON.parse(localStorage.getItem("aoede.ui")!).widths ?? {}))));

// Columns move: a heading dragged onto another, or ◂ ▸ in the right-click
// menu; Usual order puts them back.
const heads = () => p.$$eval(".tl-head > div", (cs) => cs.map((c) => c.textContent!.replace(/[▴▾]/g, "").trim()));
const headsBefore = await heads();
await p.evaluate(() => {
  const cells = [...document.querySelectorAll(".tl-head > div")] as HTMLElement[];
  const genre = cells.find((c) => c.textContent!.startsWith("Genre"))!;
  const title = cells.find((c) => c.textContent!.startsWith("Title"))!;
  const dt = new DataTransfer();
  genre.dispatchEvent(new DragEvent("dragstart", { bubbles: true, dataTransfer: dt }));
  const r = title.getBoundingClientRect();
  title.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt, clientX: r.left + 2, clientY: r.top + 5 }));
  title.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt, clientX: r.left + 2, clientY: r.top + 5 }));
});
const headsMoved = await heads();
check("a heading dragged onto another moves its column there", headsMoved.indexOf("Genre") === headsMoved.indexOf("Title") - 1 && headsMoved.length === headsBefore.length, headsMoved);
const rowGenre = await p.$$eval(".tl-row:not([hidden])", (rs, i) => rs.find((r) => r.children[i]?.textContent)?.children[i].textContent, headsMoved.indexOf("Genre"));
check("and the rows follow", ["Soundtrack", "Pop", "Rock", ""].includes(rowGenre ?? "x"), rowGenre);
check("the order is kept", await p.evaluate(() => { const c = JSON.parse(localStorage.getItem("aoede.ui")!).columns; return c.indexOf("genre") === c.indexOf("title") - 1; }));
const th = await p.$eval(".tl-head", (h) => { const r = h.getBoundingClientRect(); return { x: r.left + 200, y: r.top + 8 }; });
await p.mouse.click(th.x, th.y, { button: "right" });
await p.waitForSelector(".columns-menu");
await p.evaluate(() => ([...document.querySelectorAll(".columns-menu button")].find((b) => b.getAttribute("title") === "Move Genre right") as HTMLElement).click());
const headsArrow = await heads();
check("▸ in the menu moves a column right", headsArrow.indexOf("Genre") === headsArrow.indexOf("Title") + 1, headsArrow);
await shot("columns-menu");
await p.evaluate(() => ([...document.querySelectorAll(".columns-menu button")].find((b) => b.textContent === "Usual order") as HTMLElement).click());
check("Usual order puts them back", JSON.stringify(await heads()) === JSON.stringify(headsBefore), await heads());
const countAt = await p.$eval("#count", (c) => { const r = c.getBoundingClientRect(); return { x: r.left + 10, y: r.top + r.height / 2 }; });
await p.mouse.click(countAt.x, countAt.y);

// The time at the right: length, or time left when clicked.
const lenBefore = await text("#np-len");
await p.click("#np-len");
check("clicking the time shows the time left", (await text("#np-len")).startsWith("−") && !lenBefore.startsWith("−"), [lenBefore, await text("#np-len")]);
await p.click("#np-len");

// Visualizer: off by default; bars behind the bar draw while playing.
check("visualizer off at first", await p.$eval("#np-vis", (c) => (c as HTMLElement).hidden));
await p.keyboard.press(",");
await p.evaluate(() => (document.querySelector('#settings [data-tab="player"]') as HTMLElement).click());
await p.evaluate(() => [...document.querySelectorAll("#set-visual .chip")].find((c) => c.textContent === "Bars")!.dispatchEvent(new MouseEvent("click")));
await p.evaluate(() => [...document.querySelectorAll("#set-visual-place .chip")].find((c) => c.textContent === "Above the play bar")!.dispatchEvent(new MouseEvent("click")));
await p.keyboard.press("Escape");
await p.click(".tl-body");
await p.keyboard.press("Enter");
await sleep(1500);
const lit = await p.$eval("#np-vis", (c) => {
  const cv = c as HTMLCanvasElement;
  const d = cv.getContext("2d")!.getImageData(0, 0, cv.width, cv.height).data;
  let n = 0;
  for (let i = 3; i < d.length; i += 4) if (d[i] > 0) n++;
  return { n, h: cv.getBoundingClientRect().height };
});
check("the visualizer draws while playing", lit.n > 100 && lit.h > 50, lit);
const songsBottom = await p.$eval(".tl-body", (b) => b.getBoundingClientRect().bottom);
const visTop = await p.$eval("#np-vis", (c) => c.getBoundingClientRect().top);
check("above the bar it covers no songs", songsBottom <= visTop + 1, { songsBottom, visTop });
await shot("visualizer");
await p.keyboard.press(" ");
await p.evaluate(() => { const s = JSON.parse(localStorage.getItem("aoede.player")!); s.visual = "off"; localStorage.setItem("aoede.player", JSON.stringify(s)); });

// ---- Playlists -------------------------------------------------------------
const sidebarLists = () => texts("#playlists li .name");
check("starter smart playlists", (await sidebarLists()).includes("Recently added") && (await sidebarLists()).includes("Loved"), await sidebarLists());
const listRows = () => p.$$eval(".tl-row:not(.loading)", (rs) => rs.map((r) => r.querySelector("div:nth-child(4)")?.textContent ?? ""));
const titles = () => p.$$eval(".tl-row:not(.loading)", (rs) => rs.map((r) => [...r.children].map((c) => c.textContent).find((t) => /^(Overture|Derezzed|Say You, Say Me|Crazy For You|Converted Tune)$/.test(t!)) ?? ""));
const openList = async (name: string) => {
  await p.evaluate((name) => [...document.querySelectorAll("#playlists li")].find((li) => li.querySelector(".name")?.textContent === name)?.dispatchEvent(new MouseEvent("click", { bubbles: true })), name);
  await sleep(900);
};

// A new playlist from the + menu.
await p.click("#pl-new");
await p.evaluate(() => [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "New playlist…")!.click());
await p.waitForSelector("#ask[open]");
await p.$eval("#ask-text", (i) => { (i as HTMLInputElement).value = ""; });
await p.type("#ask-text", "Workout");
await p.keyboard.press("Enter");
await sleep(900);
check("a new playlist opens, empty", (await text("#pl-head h2")) === "Workout" && (await text("#count")).startsWith("0 songs"), [await text("#pl-head h2"), await text("#count")]);

// P adds the selected song through the picker; dragging a row onto the playlist adds another.
await p.evaluate(() => { for (const li of document.querySelectorAll("#libs li")) if (li.textContent === "Music") (li as HTMLElement).click(); });
await sleep(800);
await p.keyboard.press("/");
await p.keyboard.type("tron");
await sleep(800);
await p.keyboard.press("Enter");
await p.keyboard.press("p");
await p.waitForSelector("#pick[open]");
await p.type("#pick-filter", "work");
await p.keyboard.press("Enter");
await sleep(700);
check("P adds to a playlist", (await text("#np-toast")).startsWith("Added 1 song to “Workout”"), await text("#np-toast"));
await p.keyboard.press("j");
await p.evaluate(() => {
  const dt = new DataTransfer();
  const row = document.querySelector(".tl-row.sel")!;
  row.dispatchEvent(new DragEvent("dragstart", { bubbles: true, dataTransfer: dt }));
  const li = [...document.querySelectorAll("#playlists li")].find((x) => x.querySelector(".name")?.textContent === "Workout")!;
  li.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt }));
  // Over its name: still the same target, still marked.
  li.dispatchEvent(new DragEvent("dragleave", { bubbles: true, relatedTarget: li.querySelector(".name") }));
  (window as any).dropMark = li.classList.contains("drop") && getComputedStyle(li, "::after").content.includes("Add here");
  li.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt }));
});
check("the playlist under a dragged song is marked “Add here”", await p.evaluate(() => (window as any).dropMark), "");
await sleep(800);
check("dragging a song onto a playlist adds it", (await text("#np-toast")).startsWith("Added 1 song"), await text("#np-toast"));
await p.keyboard.press("j");
await p.keyboard.press("p");
await p.waitForSelector("#pick[open]");
await p.keyboard.press("Enter");
await sleep(700);
check("adding a song twice keeps one", (await text("#np-toast")).startsWith("Already in"), await text("#np-toast"));
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(500);
await p.keyboard.press("/");
await p.keyboard.type("crazy");
await sleep(800);
await p.keyboard.press("Enter");
await p.keyboard.press("p");
await p.waitForSelector("#pick[open]");
await p.type("#pick-filter", "Workout");
await p.keyboard.press("Enter");
await sleep(600);
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(500);

// In the playlist: its own order, moved with Alt+↓, one taken out with Delete.
await openList("Workout");
check("the playlist keeps the order songs were added in", JSON.stringify(await titles()) === JSON.stringify(["Overture", "Derezzed", "Crazy For You"]), await titles());
check("the order column", (await p.$$eval(".tl-row:not(.loading) > div:first-child", (cs) => cs.map((c) => c.textContent))).join() === "1,2,3");
await p.click(".tl-body");
await p.keyboard.press("Home");
await p.keyboard.down("Alt");
await p.keyboard.press("ArrowDown");
await p.keyboard.up("Alt");
await sleep(800);
check("Alt+↓ moves a song down", JSON.stringify(await titles()) === JSON.stringify(["Derezzed", "Overture", "Crazy For You"]), await titles());
check("the moved song stays selected", (await p.$eval(".tl-row.sel", (r) => r.textContent)).includes("Overture"));
// Dragging a row to the top.
await p.evaluate(() => {
  const rows = document.querySelectorAll(".tl-row:not([hidden])");
  const dt = new DataTransfer();
  rows[2].dispatchEvent(new DragEvent("dragstart", { bubbles: true, dataTransfer: dt }));
  const top = rows[0] as HTMLElement;
  const box = top.getBoundingClientRect();
  top.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, dataTransfer: dt, clientY: box.top + 2 }));
  top.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt, clientY: box.top + 2 }));
});
await sleep(900);
check("dragging a row reorders", JSON.stringify(await titles()) === JSON.stringify(["Crazy For You", "Derezzed", "Overture"]), await titles());
await shot("playlist");
await p.click(".tl-body");
await p.keyboard.press("End");
await p.keyboard.press("Delete");
await sleep(900);
check("Delete takes a song out", JSON.stringify(await titles()) === JSON.stringify(["Crazy For You", "Derezzed"]), await titles());
check("the footer count follows", (await text("#count")).startsWith("2 songs"), await text("#count"));
check("the sidebar count follows", (await p.evaluate(() => [...document.querySelectorAll("#playlists li")].find((x) => x.querySelector(".name")?.textContent === "Workout")!.querySelector(".n")!.textContent)) === "2");
// Right-click menu.
await p.evaluate(() => {
  const r = document.querySelector(".tl-row:not([hidden])")!;
  const b = r.getBoundingClientRect();
  r.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: b.left + 50, clientY: b.top + 5 }));
});
await sleep(300);
const items = await texts(".menu button");
check("right-click offers the song's actions", items.includes("Play next") && items.includes("Take out of this playlist") && items.includes("Add to a playlist…"), items);
await shot("song-menu");
await p.keyboard.press("Escape");
check("Esc closes the menu", !(await p.$(".menu")));
// Playing the playlist from its header.
await p.evaluate(() => [...document.querySelectorAll("#pl-head button")].find((b) => b.textContent === "▶ Play")!.click());
await sleep(1500);
check("Play in the header plays the playlist", (await text("#np-title")) === "Crazy For You", await text("#np-title"));
await p.keyboard.press(" ");

// A smart playlist: rules, a live count, then its songs.
await p.click("#pl-new");
await p.evaluate(() => [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "New smart playlist…")!.click());
await p.waitForSelector("#smart[open]");
await p.$eval("#smart-name", (i) => { (i as HTMLInputElement).value = "Tron"; });
// Rules span every library; these titles are only in the small one.
const setRule = (i: number, field: string, op: string, value: string) => p.evaluate((i, field, op, value) => {
  const row = document.querySelectorAll("#smart-rules .rule")[i];
  const f = row.querySelector("select") as HTMLSelectElement;
  f.value = field;
  f.dispatchEvent(new Event("change", { bubbles: true }));
  const fresh = document.querySelectorAll("#smart-rules .rule")[i];
  const o = fresh.querySelectorAll("select")[1] as HTMLSelectElement;
  o.value = op;
  o.dispatchEvent(new Event("change", { bubbles: true }));
  const input = document.querySelectorAll("#smart-rules .rule")[i].querySelector("input[type=text]") as HTMLInputElement;
  input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}, i, field, op, value);
await setRule(0, "title", "is", "Derezzed");
await sleep(600);
check("the editor counts matching songs", (await text("#smart-count")) === "1 song match now" || (await text("#smart-count")) === "1 song matches now", await text("#smart-count"));
// "Any" of two rules.
await p.evaluate(() => { const sel = document.querySelector("#smart-rules .group-head select") as HTMLSelectElement; sel.value = "any"; sel.dispatchEvent(new Event("change", { bubbles: true })); });
await p.evaluate(() => [...document.querySelectorAll("#smart-rules .group.top > .row button")].find((b) => b.textContent === "+ Rule")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
await sleep(100);
await setRule(1, "title", "starts", "overt");
await sleep(600);
check("any-of rules", (await text("#smart-count")) === "2 songs match now", await text("#smart-count"));
await shot("smart-editor");
await p.click("#smart-save");
await sleep(1200);
check("a smart playlist shows its songs", (await text("#pl-head h2")) === "Tron" && (await text("#count")).startsWith("2 songs"), [await text("#pl-head h2"), await text("#count")]);
check("smart playlists sort like the library", !(await texts(".tl-head > div")).some((t) => t.startsWith("№")));
// Rename from the playlist's menu, and delete.
await p.evaluate(() => [...document.querySelectorAll("#pl-head button")].find((b) => b.textContent === "⋯")!.click());
await p.evaluate(() => [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "Rename…")!.click());
await p.waitForSelector("#ask[open]");
await p.$eval("#ask-text", (i) => { (i as HTMLInputElement).value = ""; });
await p.type("#ask-text", "Tron bits");
await p.keyboard.press("Enter");
await sleep(900);
check("renaming a playlist", (await text("#pl-head h2")) === "Tron bits" && (await sidebarLists()).includes("Tron bits"), await sidebarLists());
await p.evaluate(() => [...document.querySelectorAll("#pl-head button")].find((b) => b.textContent === "⋯")!.click());
await p.evaluate(() => [...document.querySelectorAll(".menu button")].find((b) => b.textContent === "Delete…")!.click());
await p.waitForSelector("#ask[open]");
await p.click("#ask-ok");
await p.waitForFunction(() => ![...document.querySelectorAll("#playlists li .name")].some((n) => n.textContent === "Tron bits"), { timeout: 5000 }).catch(() => {});
check("deleting a playlist", !(await sidebarLists()).includes("Tron bits") && (await p.$eval("#pl-head", (e) => (e as HTMLElement).hidden)), await sidebarLists());
await openList("Workout");
await p.focus("#q");
await p.keyboard.press("Escape");

// A mix with a cue sheet: chapters, moving between them, and resuming.
await p.evaluate(() => [...document.querySelectorAll(".side li")].find((li) => li.textContent === "Sets")!.click());
await p.waitForFunction(() => document.querySelectorAll(".tl-row:not(.loading)").length === 1, { timeout: 5000 }).catch(() => {});
await p.click(".tl-body");
await p.keyboard.press("Home");
await p.keyboard.press("Enter");
await p.waitForFunction(() => !document.getElementById("np-chapter")!.hidden, { timeout: 8000 }).catch(() => {});
const chapter = () => text("#np-chapter");
check("a mix shows its chapter", (await chapter()) === "1/3Warm up", await chapter());
await p.keyboard.press("]");
await sleep(800);
np = await playing();
check("] moves to the next chapter", (await chapter()) === "2/3Peak — Guest" && seconds(np.now!) >= 40 && np.title === "Sunrise set", [await chapter(), np]);
await p.click("#np-chapter");
await sleep(300);
const choices = await texts(".menu button");
check("the chapter list", choices.length === 3 && choices[2].includes("1:20") && choices[2].includes("Cool down")
  && await p.$eval(".menu button.current", (b) => b.textContent!.includes("Peak")), choices);
await shot("chapters");
await p.evaluate(() => [...document.querySelectorAll(".menu button")].find((b) => b.textContent!.includes("Cool down"))!.click());
await sleep(800);
check("choosing a chapter jumps there", (await chapter()).startsWith("3/3") && seconds((await playing()).now!) >= 80, await chapter());
await p.keyboard.press("[");
await sleep(800);
check("[ at a chapter's start goes back one", (await chapter()).startsWith("2/3"), await chapter());
// Stopping part way: the place is kept on the server.
await p.keyboard.press(" ");
await sleep(800);
const setId = await p.evaluate(async () => (await (await fetch("api/tracks/ids?library=" + (await (await fetch("api/libraries")).json()).find((l: { name: string }) => l.name === "Sets").id)).json())[0]);
const kept = await p.evaluate(async (id) => (await (await fetch(`api/play/${id}`)).json()).resume_ms, setId);
check("where a mix stopped is kept", kept >= 40000 && kept < 50000, kept);
// Something else, then the mix again: it carries on.
await p.evaluate(() => [...document.querySelectorAll(".side li")].find((li) => li.textContent === "Music")!.click());
await sleep(600);
await p.keyboard.press("/");
await p.keyboard.type("Overture");
await p.waitForFunction(() => document.querySelectorAll(".tl-row:not(.loading)").length === 1, { timeout: 5000 }).catch(() => {});
await sleep(300);
await p.keyboard.press("Enter"); // from the search box to the list
await p.keyboard.press("Enter"); // play
await p.waitForFunction(() => document.getElementById("np-title")!.textContent === "Overture", { timeout: 8000 }).catch(() => {});
check("another song plays after the mix", (await playing()).title === "Overture", await playing());
await p.keyboard.press(" ");
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);
check("unfinished mixes are listed", (await sidebarLists()).includes("Unfinished"), await sidebarLists());
await openList("Unfinished");
check("the unfinished mix is in it", (await text("#count")).startsWith("1 song"), await text("#count"));
await p.click(".tl-body");
await p.keyboard.press("Home");
await p.keyboard.press("Enter");
await p.waitForFunction(() => document.getElementById("np-title")!.textContent === "Sunrise set", { timeout: 8000 }).catch(() => {});
await sleep(1200);
np = await playing();
check("a mix carries on where it stopped", seconds(np.now!) >= 40 && /Carrying on from 0:4/.test(await text("#np-toast")), [np, await text("#np-toast")]);
await p.evaluate(() => (document.querySelector("#np-toast button") as HTMLElement).click());
await sleep(800);
check("Start over", seconds((await playing()).now!) <= 2, await playing());
await p.keyboard.press(" ");
await p.focus("#q");
await p.keyboard.press("Escape");

// The inbox: upload, place, plan, add.
await p.evaluate(() => (document.querySelector('[data-page="inbox"]') as HTMLElement).click());
await sleep(600);
check("the inbox starts empty", !(await p.$eval("#inbox-empty", (e) => (e as HTMLElement).hidden)));
check("a read-only library is said plainly", /Sets: Aoede may not write/.test(await text("#inbox-note")), await text("#inbox-note"));
const picker = await p.$("#inbox-files");
await (picker as any).uploadFile(`${OUT}/uploads/Upload Artist - New Song.mp3`, `${OUT}/uploads/copy of Overture.mp3`, `${OUT}/uploads/broken.mp3`);
await p.waitForFunction(() => document.querySelectorAll("#inbox-list tr").length === 3, { timeout: 10000 }).catch(() => {});
const inboxRows = () => p.$$eval("#inbox-list tr", (rs) => rs.map((r) => r.textContent ?? ""));
check("uploads land in the inbox", (await inboxRows()).length === 3 && (await text("#inbox-n")) === "3", await inboxRows());
check("a copy of a song in the library is marked", (await inboxRows()).some((r) => r.includes("copy of Overture") && r.includes("already in the library")), await inboxRows());
for (const name of ["New Song", "broken.mp3"]) {
  await p.evaluate((name) => {
    const row = [...document.querySelectorAll("#inbox-list tr")].find((r) => r.textContent!.includes(name))!;
    const s = row.querySelector("select") as HTMLSelectElement;
    s.value = [...s.options].find((o) => o.text === "Music")!.value;
    s.dispatchEvent(new Event("change"));
  }, name);
  await sleep(800);
}
const goes = await p.evaluate(() => ([...document.querySelectorAll("#inbox-list tr")].find((r) => r.textContent!.includes("New Song"))!.querySelector("td.goes input") as HTMLInputElement).placeholder);
check("the naming template proposes a path", goes === "Upload Artist/2020 - Fresh/01 New Song.mp3", goes);
// The copy, aimed at the file it copies: refused before anything happens.
await p.evaluate(() => {
  const row = [...document.querySelectorAll("#inbox-list tr")].find((r) => r.textContent!.includes("copy of Overture"))!;
  const s = row.querySelector("select") as HTMLSelectElement;
  s.value = [...s.options].find((o) => o.text === "Music")!.value;
  s.dispatchEvent(new Event("change"));
});
await sleep(800);
await p.evaluate(() => {
  const row = [...document.querySelectorAll("#inbox-list tr")].find((r) => r.textContent!.includes("copy of Overture"))!;
  const i = row.querySelector("td.goes input") as HTMLInputElement;
  i.value = "Tron/CD1/01.mp3";
  i.dispatchEvent(new Event("change"));
  (row.querySelector("input[type=checkbox]") as HTMLInputElement).click();
});
await sleep(800);
await p.click("#inbox-add");
await p.waitForSelector("#plan[open]");
check("a file is never put over another", /never overwritten/.test(await text("#plan-steps")) && await p.$eval("#plan-ok", (b) => (b as HTMLElement).hidden), await text("#plan-steps"));
await p.click("#plan-cancel");
await sleep(300);
// The new song and the damaged one.
await p.evaluate(() => {
  for (const r of document.querySelectorAll("#inbox-list tr")) {
    const box = r.querySelector("input[type=checkbox]") as HTMLInputElement;
    if (box.checked !== !r.textContent!.includes("copy of Overture")) box.click();
  }
});
await p.click("#inbox-add");
await p.waitForSelector("#plan[open]");
check("the plan lists where it goes", (await text("#plan-steps")).includes("Music › Upload Artist/2020 - Fresh/01 New Song.mp3"), await text("#plan-steps"));
await shot("plan");
await p.click("#plan-ok");
await p.waitForFunction(() => /^Added/.test(document.getElementById("plan-text")!.textContent!), { timeout: 10000 }).catch(() => {});
check("the plan is applied", (await text("#plan-text")).startsWith("Added 2 files"), await text("#plan-text"));
const landed = await Deno.stat(`${OUT}/music/Upload Artist/2020 - Fresh/01 New Song.mp3`).then(() => true, () => false);
check("the file is in the library folder", landed);
await p.click("#plan-cancel");
await sleep(800);
check("added uploads leave the inbox", (await inboxRows()).length === 1 && (await text("#inbox-n")) === "1", await inboxRows());
await p.click("#inbox-history");
await sleep(500);
check("the change is logged", (await text("#inbox-log-rows")).includes("Upload Artist/2020 - Fresh/01 New Song.mp3"), await text("#inbox-log-rows"));
await shot("inbox");
// It is in the library at once, no scan needed.
await p.evaluate(() => [...document.querySelectorAll(".side li")].find((li) => li.textContent === "Music")!.click());
await sleep(600);
await p.keyboard.press("/");
await p.keyboard.type("New Song");
await p.waitForFunction(() => document.querySelectorAll(".tl-row:not(.loading)").length === 1, { timeout: 5000 }).catch(() => {});
check("the added song is in the library", (await texts(".tl-row:not(.loading)")).some((t) => t.includes("New Song") && t.includes("Upload Artist")), await texts(".tl-row:not(.loading)"));
await p.focus("#q");
await p.keyboard.press("Escape");

// A copy of a song can still be added on purpose, at another path.
await sleep(800); // the search box's late refresh after Escape
await p.evaluate(() => (document.querySelector('[data-page="inbox"]') as HTMLElement).click());
await sleep(800);
await p.evaluate(() => {
  const row = [...document.querySelectorAll("#inbox-list tr")].find((r) => r.textContent!.includes("copy of Overture"))!;
  const i = row.querySelector("td.goes input") as HTMLInputElement;
  i.value = "Copies/Overture.mp3";
  i.dispatchEvent(new Event("change"));
});
await sleep(800);
await p.evaluate(() => (document.querySelector("#inbox-list tr input[type=checkbox]") as HTMLInputElement).click());
await p.click("#inbox-add");
await p.waitForSelector("#plan[open]");
await p.click("#plan-ok");
await p.waitForFunction(() => /^Added/.test(document.getElementById("plan-text")!.textContent!), { timeout: 10000 }).catch(() => {});
await p.click("#plan-cancel");

// Library health: the damage check, duplicates, leftovers.
await p.evaluate(() => (document.querySelector('[data-page="health"]') as HTMLElement).click());
await sleep(1000);
await p.evaluate(() => {
  const s = document.getElementById("health-library") as HTMLSelectElement;
  s.value = [...s.options].find((o) => o.text === "Music")!.value;
  s.dispatchEvent(new Event("change"));
});
const t0 = Date.now();
await p.waitForFunction(() => /checked for damage/.test(document.getElementById("health-summary")!.textContent!), { timeout: 30000 }).catch(() => {});
await sleep(500);
console.log(`     (the health report took about ${Date.now() - t0} ms)`);
const summary = (id: string) => p.$eval(`#health-${id} summary`, (e) => e.textContent ?? "");
check("nothing is checked before the check", /not yet/.test(await text("#health-summary")), await text("#health-summary"));
await p.click("#health-check");
await p.waitForFunction(() => /The last check finished/.test(document.getElementById("health-progress")!.textContent!), { timeout: 60000 }).catch(() => {});
await sleep(2000);
check("the damage check finds the damaged file", (await summary("damaged")).includes("1") && (await text("#health-damaged")).includes("02 Broken.mp3") && /Damaged from/.test(await text("#health-damaged")), [await text("#health-progress"), await text("#health-damaged")]);
check("damaged M4A files are listed (none here)", /Damaged M4A files\s*none/.test(await summary("mp4")), await summary("mp4"));
check("duplicates are listed", (await text("#health-duplicates")).includes("Copies/Overture.mp3") && (await text("#health-duplicates")).includes("Tron/CD1/01.mp3"), await text("#health-duplicates"));
check("leftovers are listed", (await text("#health-leftovers")).includes("Hits/Thumbs.db"), await text("#health-leftovers"));
await shot("health");
// Show one copy of each song: the copy marked shown is the only one in the
// song list; Show this copy picks the other.
const total = () => p.evaluate(async () => (await (await fetch("/api/tracks?limit=1")).json()).total as number);
const allSongs = await total();
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="smartlists"]') as HTMLElement).click());
await p.waitForFunction(() => /another copy/.test(document.getElementById("one-copy-msg")!.textContent!), { timeout: 5000 }).catch(() => {});
check("Settings says how many songs have a copy", /^2 songs have another copy; on, 1 of them/.test(await text("#one-copy-msg")), await text("#one-copy-msg"));
await p.click("#set-one-copy");
for (let i = 0; i < 50 && (await total()) !== allSongs - 1; i++) await sleep(100);
check("one copy on: one song fewer in the list", (await total()) === allSongs - 1, [allSongs, await total()]);
await p.evaluate(() => (document.getElementById("settings") as HTMLDialogElement).close());
const shownPath = () => p.$$eval("#health-duplicates .item", (is) => is.find((i) => [...i.querySelectorAll(".badge")].some((b) => b.textContent === "shown"))?.querySelector(".path")?.textContent ?? "");
const wasShown = await shownPath();
await p.evaluate(() => ([...document.querySelectorAll("#health-duplicates button")].find((b) => b.textContent === "Show this copy") as HTMLElement).click());
await p.waitForFunction((w) => {
  const i = [...document.querySelectorAll("#health-duplicates .item")].find((i) => [...i.querySelectorAll(".badge")].some((b) => b.textContent === "shown"));
  return i && i.querySelector(".path")!.textContent !== w;
}, { timeout: 5000 }, wasShown).catch(() => {});
check("Show this copy moves which copy is shown", wasShown !== "" && (await shownPath()) !== "" && (await shownPath()) !== wasShown, [wasShown, await shownPath()]);
await p.evaluate(() => fetch("/api/settings/one-copy", { method: "PUT", headers: { "content-type": "application/json", "x-aoede": "1" }, body: JSON.stringify({ on: false }) }));
check("one copy off: every song again", (await total()) === allSongs, [allSongs, await total()]);
await shot("health");
await p.evaluate(() => [...document.querySelectorAll("#health-duplicates button")].find((b) => b.textContent!.startsWith("Choose every"))!.click());
await sleep(300);
await p.click("#health-trash-dups");
await p.waitForSelector("#plan[open]");
const keptPath = await p.$eval("#health-duplicates input[type=radio]:checked", (r) => r.closest(".item")!.querySelector(".path")!.textContent);
const trashedPath = keptPath!.includes("Copies/") ? "Tron/CD1/01.mp3" : "Copies/Overture.mp3";
check("the trash plan lists the copy", (await text("#plan-steps")).includes(trashedPath) && (await text("#plan-title")).startsWith("Move 1 file"), [await text("#plan-steps"), keptPath]);
await p.click("#plan-ok");
await p.waitForFunction(() => /^Moved/.test(document.getElementById("plan-text")!.textContent!), { timeout: 10000 }).catch(() => {});
check("the copy is moved to the trash", (await text("#plan-text")).startsWith("Moved 1 file"), await text("#plan-text"));
const inTrash = await Array.fromAsync(Deno.readDir(`${OUT}/music/.aoede-trash`)).then((d) => d.length > 0, () => false);
check("the trash folder holds it", inTrash);
await p.click("#plan-cancel");
await sleep(1200);
check("no duplicates are left", (await summary("duplicates")).includes("none"), await summary("duplicates"));
// Damaged songs are flagged in the lists, not hidden.
await p.evaluate(() => [...document.querySelectorAll(".side li")].find((li) => li.textContent === "Music")!.click());
await sleep(600);
await p.keyboard.press("/");
await p.keyboard.type("Broken");
await p.waitForFunction(() => document.querySelectorAll(".tl-row:not(.loading)").length === 1, { timeout: 5000 }).catch(() => {});
check("a damaged song is flagged in the list", (await texts(".tl-row:not(.loading)")).some((t) => t.includes("⚠ Broken")), await texts(".tl-row:not(.loading)"));
// A double-click on a song not yet selected plays it, and its row shows ▶
// (❚❚ when paused).
await p.focus("#q");
const brokenRow = await p.$eval(".tl-row:not(.loading)", (r) => { const b = r.getBoundingClientRect(); return { x: b.x + b.width / 2, y: b.y + b.height / 2 }; });
await p.mouse.click(brokenRow.x, brokenRow.y, { count: 1 });
await p.mouse.click(brokenRow.x, brokenRow.y, { count: 2 });
await p.waitForFunction(() => document.getElementById("np-title")!.textContent === "Broken", { timeout: 5000 }).catch(() => {});
await sleep(800);
const markShown = () => p.evaluate(() => {
  const m = document.querySelector(".tl-row.playing .now-mark");
  return m ? getComputedStyle(m, "::before").content : null;
});
check("double-clicking a song plays it, marked ▶", (await text("#np-title")) === "Broken" && (await markShown()) === '"▶"', [await text("#np-title"), await markShown()]);
await p.click("#np-play");
await sleep(500);
check("paused, the mark is ❚❚", (await markShown()) === '"❚❚"', await markShown());
await p.focus("#q");
await p.keyboard.press("Escape");
await sleep(600);

// The sidebar folds away and back with \ (and its button), and stays so.
const sideShown = () => p.$eval("#side", (e) => getComputedStyle(e).display !== "none");
await p.evaluate(() => (document.activeElement as HTMLElement)?.blur());
await p.keyboard.press("\\");
await sleep(300);
const folded = !(await sideShown()) && JSON.parse((await p.evaluate(() => localStorage.getItem("aoede.ui")))!).side === false
  && await p.evaluate(() => document.querySelector("main")!.getBoundingClientRect().width > innerWidth * 0.6);
await p.click("#toggle-side");
await sleep(300);
check("the sidebar folds away and comes back", folded && await sideShown(), folded);

// Downloading a playlist for a phone: a zip of its songs and an .m3u8.
const cdp = await p.createCDPSession();
await cdp.send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: `${OUT}/downloads` });
await p.evaluate(() => [...document.querySelectorAll("#playlists li")].find((x) => x.querySelector(".name")?.textContent === "Workout")!.dispatchEvent(new MouseEvent("click", { bubbles: true })));
await sleep(1000);
await p.evaluate(() => [...document.querySelectorAll("#pl-head button")].find((b) => b.textContent!.includes("Download"))!.click());
await p.waitForSelector("#ask[open]");
check("a download says what it holds and that it only copies", /2 songs/.test(await text("#ask-title")) && /nothing is moved or removed/.test(await text("#ask-note")), [await text("#ask-title"), await text("#ask-note")]);
await p.click("#ask-ok");
let zipName = "";
for (let i = 0; i < 40 && !zipName; i++) {
  await sleep(250);
  zipName = await Array.fromAsync(Deno.readDir(`${OUT}/downloads`)).then((d) => d.map((e) => e.name).find((n) => n.endsWith(".zip")) ?? "", () => "");
}
check("the playlist downloads as a zip", zipName === "Workout.zip", zipName);

// Backups and export, in Settings.
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="backups"]') as HTMLElement).click());
await sleep(500);
await p.click("#bk-now");
await p.waitForFunction(() => /^Done/.test(document.getElementById("bk-msg")!.textContent!), { timeout: 10000 }).catch(() => {});
await sleep(500);
check("Back up now makes a backup, listed", (await text("#bk-list")).includes("made here"), [await text("#bk-msg"), await text("#bk-list")]);
const exported = await p.evaluate(async () => (await fetch("api/export")).json());
check("the export holds the playlists", exported.aoede_export === 1 && exported.playlists.some((x: { name: string }) => x.name === "Workout"), exported.playlists?.length);
await shot("backups");
await p.keyboard.press("Escape");
await sleep(300);

// About, in Settings.
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="about"]') as HTMLElement).click());
await p.waitForFunction(() => document.getElementById("about-version")!.textContent !== "…", { timeout: 5000 }).catch(() => {});
const about = await text('#settings [data-panel="about"]');
check("About names the maker, the moon and the version", about.includes("crome1394") && about.includes("Jupiter") && /not affiliated/i.test(about) && /0\.1\.0/.test(about), about);
await shot("about");
await p.evaluate(() => (document.querySelector('#settings [data-tab="appearance"]') as HTMLElement).click());
await p.keyboard.press("Escape");
await sleep(300);

// Libraries page.
await p.evaluate(() => (document.querySelector('[data-page="libraries"]') as HTMLElement).click());
await sleep(600);
const libs = await texts("#libraries tbody tr td:first-child");
check("libraries page lists both", libs.includes("Music") && libs.includes("Big"), libs);
const totals = await p.$$eval("#libraries tfoot tr.total > *", (cs) => cs.map((c) => c.textContent));
const trackSum = (await p.$$eval("#libraries tbody tr", (rs) => rs.map((r) => Number(r.children[3].textContent!.replace(/,/g, ""))))).reduce((a, b) => a + b, 0);
check("a last row adds the libraries up", totals[0]!.startsWith("All") && Number(totals[3]!.replace(/,/g, "")) === trackSum && /GB|MB/.test(totals[5]!), { totals, trackSum });
await shot("libraries");

// An admin adds a library by choosing its folder on the server, renames
// it, leaves a folder out of scans and takes it back, then removes it.
const libRow = (name: string) => p.evaluate((name) => [...document.querySelectorAll("#libraries tbody tr")].findIndex((tr) => tr.firstElementChild!.textContent === name), name);
const libButton = (name: string, label: string) => p.evaluate((name, label) => {
  const tr = [...document.querySelectorAll("#libraries tbody tr")].find((tr) => tr.firstElementChild!.textContent === name);
  const b = [...tr!.querySelectorAll("button")].find((b) => b.textContent === label) as HTMLElement;
  b.click();
}, name, label);
const intoFolder = async (name: string) => {
  await p.waitForFunction((name) => [...document.querySelectorAll("#lib-subs button")].some((b) => b.textContent === `📁 ${name}`), { timeout: 5000 }, name);
  await p.evaluate((name) => ([...document.querySelectorAll("#lib-subs button")].find((b) => b.textContent === `📁 ${name}`) as HTMLElement).click(), name);
  await p.waitForFunction((name) => document.getElementById("lib-here")!.textContent!.endsWith(`/${name}`), { timeout: 5000 }, name);
};
await p.click("#lib-new");
await p.type("#lib-name", "Extra");
await p.$eval("#lib-path", (e, dir) => { (e as HTMLInputElement).value = dir; e.dispatchEvent(new Event("change")); }, OUT);
await intoFolder("extra");
await p.click("#lib-use");
check("the folder picker fills in the folder", (await p.$eval("#lib-path", (e) => (e as HTMLInputElement).value)).endsWith("/extra"));
await shot("library-add");
await p.click("#lib-save");
const waitRow = (name: string, there = true) => p.waitForFunction((name, there) => [...document.querySelectorAll("#libraries tbody tr")].some((tr) => tr.firstElementChild!.textContent === name) === there, { timeout: 5000 }, name, there).catch(() => {});
await waitRow("Extra");
check("an admin adds a library from the page", (await libRow("Extra")) >= 0 && (await p.$eval("#lib-form", (e) => (e as HTMLElement).hidden)), await text("#progress"));
await p.click("#lib-new");
await p.type("#lib-name", "Again");
await p.$eval("#lib-path", (e, dir) => { (e as HTMLInputElement).value = `${dir}/music/Hits`; }, OUT);
await p.click("#lib-save");
await p.waitForFunction(() => /overlaps/.test(document.getElementById("lib-msg")!.textContent!), { timeout: 5000 }).catch(() => {});
check("a folder inside another library is refused", /overlaps library "Music"/.test(await text("#lib-msg")), await text("#lib-msg"));
await p.click("#lib-cancel");
await libButton("Extra", "Change…");
await p.$eval("#lib-name", (e) => { (e as HTMLInputElement).value = "Extra two"; });
await p.click("#lib-save");
await waitRow("Extra two");
check("a library is renamed", (await libRow("Extra two")) >= 0 && (await libRow("Extra")) < 0, await text("#progress"));
await libButton("Music", "Change…");
await intoFolder("Hits");
await p.click("#lib-skip-here");
await p.waitForFunction(() => document.getElementById("lib-skips")!.textContent!.includes("Hits"), { timeout: 5000 }).catch(() => {});
check("a folder is left out of scans", (await text("#lib-skips")).includes("Hits"), await text("#lib-skips"));
await shot("library-change");
await p.evaluate(() => ([...document.querySelectorAll("#lib-skips button")].find((b) => b.textContent === "Scan it again") as HTMLElement).click());
await p.waitForFunction(() => document.getElementById("lib-skips")!.textContent!.includes("Nothing"), { timeout: 5000 }).catch(() => {});
check("and taken back in", (await text("#lib-skips")).includes("Nothing"), await text("#lib-skips"));
await p.click("#lib-cancel");
await libButton("Extra two", "Remove…");
await p.waitForSelector("#ask[open]", { timeout: 5000 });
await p.click("#ask-ok");
await waitRow("Extra two", false);
check("a library is removed", (await libRow("Extra two")) < 0, await text("#progress"));

// People: the admin adds someone who may only listen; she signs in by
// name, sees no Manage pages, and has her own playlists and ratings.
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="users"]') as HTMLElement).click());
await p.waitForSelector("#users-list tr", { timeout: 5000 });
await p.type("#users-name", "Daughter");
await p.type("#users-password", "her own password");
await p.click('#users-add button[type="submit"]');
await p.waitForFunction(() => document.getElementById("users-list")!.textContent!.includes("Daughter"), { timeout: 5000 }).catch(() => {});
check("an admin adds a person on the Users tab", (await text("#users-list")).includes("Daughter") && /Added Daughter/.test(await text("#users-msg")), await text("#users-msg"));
await shot("users");
// The first person starts as "admin"; renaming works, and back again.
const renameFirst = async (to: string) => {
  await p.evaluate(() => ([...document.querySelectorAll("#users-list button")].find((b) => b.textContent === "Rename…") as HTMLElement).click());
  await p.$eval("#users-msg input", (i) => { (i as HTMLInputElement).value = ""; });
  await p.type("#users-msg input", to);
  await p.click('#users-msg button[type="submit"]');
  await p.waitForFunction((n: string) => document.getElementById("users-list")!.textContent!.includes(n), { timeout: 5000 }, to).catch(() => {});
};
await renameFirst("Dad");
check("an admin can rename someone", (await text("#users-list")).includes("Dad"), await text("#users-msg"));
await renameFirst("admin");
await p.keyboard.press("Escape");
await sleep(300);

const other = await browser.createBrowserContext();
const q = await other.newPage();
await q.setViewport({ width: 1400, height: 900 });
await q.goto(BASE, { waitUntil: "networkidle0" });
const qText = (sel: string) => q.$eval(sel, (e) => e.textContent || "");
check("with two people, signing in asks for a name", await q.$eval("#signin-name-row", (e) => !(e as HTMLElement).hidden));
await q.type("#signin-name", "daughter");
await q.type("#signin-password", "her own password");
await q.click("#signin-go");
await q.waitForFunction(() => document.getElementById("signin")!.hidden, { timeout: 10000 }).catch(() => {});
await sleep(1500);
const hidden = await q.evaluate(() => ({
  inbox: (document.querySelector('[data-page="inbox"]') as HTMLElement).hidden,
  health: (document.querySelector('[data-page="health"]') as HTMLElement).hidden,
  libraries: (document.querySelector('[data-page="libraries"]') as HTMLElement).hidden,
  addLibrary: (document.getElementById("lib-new") as HTMLElement).hidden,
  editingTab: (document.querySelector('#settings [data-tab="editing"]') as HTMLElement).hidden,
  scan: document.getElementById("scan")!.offsetParent === null,
}));
check("a listener sees no Inbox, Library health, Scan or Add a library", hidden.inbox && hidden.health && !hidden.libraries && hidden.scan && hidden.addLibrary && hidden.editingTab, hidden);
const refused = await q.evaluate(async () => {
  const h = { "x-aoede": "1", "content-type": "application/json" };
  return [
    (await fetch("api/inbox")).status,
    (await fetch("api/health/report")).status,
    (await fetch("api/health/trash", { method: "POST", headers: h, body: JSON.stringify({ tracks: [1], leftovers: [] }) })).status,
    (await fetch("api/scan", { method: "POST", headers: h, body: "{}" })).status,
    (await fetch("api/backups")).status,
  ];
});
check("the server refuses her the library-wide changes", refused.every((s) => s === 403), refused);
const herLists = await q.$$eval("#playlists li", (ls) => ls.map((l) => l.textContent));
check("the admin's playlists are not hers", !herLists.some((t) => t!.includes("Workout")) && herLists.some((t) => t!.includes("Recently added")), herLists);
await q.evaluate(() => fetch("api/playlists", { method: "POST", headers: { "x-aoede": "1", "content-type": "application/json" }, body: JSON.stringify({ name: "Her mix", kind: "list" }) }));
await q.reload({ waitUntil: "networkidle0" });
await sleep(1000);
const herNow = await q.$$eval("#playlists li", (ls) => ls.map((l) => l.textContent));
check("she makes her own playlist", herNow.some((t) => t!.includes("Her mix")), herNow);
const adminLists = await p.evaluate(async () => (await (await fetch("api/playlists")).json()).map((x: { name: string }) => x.name));
check("hers is not in the admin's list", !adminLists.includes("Her mix") && adminLists.includes("Workout"), adminLists);
const rated = async (page: typeof p) => page.evaluate(async () => (await (await fetch("api/tracks?sort=rating&desc=true&limit=1")).json()).rows[0].rating);
check("ratings are each person's own", (await rated(p)) != null && (await rated(q)) == null, [await rated(p), await rated(q)]);
await q.click("#settings-button");
const tabsShown = await q.$$eval("#settings [role=tab]", (ts) => ts.filter((t) => !(t as HTMLElement).hidden).map((t) => t.textContent));
check("her Settings have no Users tab, and Export for Backups", !tabsShown.includes("Users") && tabsShown.includes("Export"), tabsShown);
await q.evaluate(() => (document.querySelector('#settings [data-tab="account"]') as HTMLElement).click());
await q.waitForFunction(() => document.getElementById("acct-name")!.textContent, { timeout: 5000 }).catch(() => {});
check("Account says who is signed in", (await qText("#acct-name")) === "Daughter" && /listen/.test(await qText("#acct-may")), await qText("#acct-may"));
await q.screenshot({ path: `${OUT}/listener-account.png` });
await q.keyboard.press("Escape");
await q.screenshot({ path: `${OUT}/listener.png` });
await other.close();

// One folder read again, then forgotten and read again; the files stay.
await p.keyboard.press("Escape").catch(() => {});
await p.evaluate(() => (document.querySelector('[data-page="libraries"]') as HTMLElement).click());
await sleep(600);
await libButton("Music", "Scan a folder…");
const intoRescan = async (name: string) => {
  await p.waitForFunction((name) => [...document.querySelectorAll("#rescan-subs button")].some((b) => b.textContent === `📁 ${name}`), { timeout: 5000 }, name);
  await p.evaluate((name) => ([...document.querySelectorAll("#rescan-subs button")].find((b) => b.textContent === `📁 ${name}`) as HTMLElement).click(), name);
  await p.waitForFunction((name) => document.getElementById("rescan-here")!.textContent!.endsWith(`/${name}`), { timeout: 5000 }, name);
};
await intoRescan("Tron");
await p.waitForFunction(() => /2 songs here/.test(document.getElementById("rescan-counts")!.textContent!), { timeout: 5000 }).catch(() => {});
check("Scan a folder… says what is in it", /2 songs here/.test(await text("#rescan-counts")), await text("#rescan-counts"));
await shot("rescan");
await p.click("#rescan-read");
await p.waitForFunction(() => /Last scan, of “Tron”/.test(document.getElementById("progress")!.textContent!), { timeout: 15000 }).catch(() => {});
check("the folder is read again", /Last scan, of “Tron” in Music/.test(await text("#progress")) && /2 read/.test(await text("#progress")), await text("#progress"));
await libButton("Music", "Scan a folder…");
await intoRescan("Tron");
await intoRescan("CD2");
await p.waitForFunction(() => /1 song here/.test(document.getElementById("rescan-counts")!.textContent!), { timeout: 5000 }).catch(() => {});
await p.click("#rescan-forget");
await p.waitForSelector("#ask[open]", { timeout: 5000 });
check("forgetting asks first, saying the files stay", /Forget the 1 song in “Tron\/CD2”/.test(await text("#ask")) && /files are not touched/.test(await text("#ask")), await text("#ask"));
await p.click("#ask-ok");
await p.waitForFunction(() => /forgot 1 song/.test(document.getElementById("progress")!.textContent!) && /Last scan/.test(document.getElementById("progress")!.textContent!), { timeout: 15000 }).catch(() => {});
check("forgotten and read again, as new", /forgot 1 song, then .*1 new/.test(await text("#progress")), await text("#progress"));
await shot("rescan-done");

// Every window moves, those without a heading strip too: help, by its
// title; the question box, by its edge.
const dragBy = async (sel: string, x: number, y: number) => {
  const box = () => p.$eval(sel, (d) => { const r = d.getBoundingClientRect(); return { x: Math.round(r.left), y: Math.round(r.top) }; });
  const before = await box();
  await p.mouse.move(before.x + x, before.y + y);
  await p.mouse.down();
  await p.mouse.move(before.x + x - 100, before.y + y + 30, { steps: 4 });
  await p.mouse.up();
  const after = await box();
  return after.x === before.x - 100 && after.y === before.y + 30 ? "" : JSON.stringify({ before, after });
};
await p.keyboard.press("Escape").catch(() => {});
await p.click("#help-button");
await p.waitForSelector("#help[open]");

await p.$eval("#help", (d) => { d.scrollTop = 0; });
const helpTitle2 = await p.$eval("#help h2", (h) => { const r = h.getBoundingClientRect(), d = h.closest("dialog")!.getBoundingClientRect(); return { x: r.left - d.left + 10, y: r.top - d.top + r.height / 2 }; });
const helpMoved = await dragBy("#help", helpTitle2.x, helpTitle2.y);
check("the help window moves by its title", helpMoved === "", helpMoved);
await p.keyboard.press("Escape");
await p.evaluate(() => (document.getElementById("ask") as HTMLDialogElement).showModal());
const askMoved = await dragBy("#ask", 4, 40);
check("the question box moves by its edge", askMoved === "", askMoved);
await p.evaluate(() => (document.getElementById("ask") as HTMLDialogElement).close());

// Go to (Ctrl+K): a playlist, then All music, by name; the list has the keys.
await p.keyboard.press("Escape").catch(() => {});
await p.click(".tl-body").catch(() => {});
await p.keyboard.down("Control");
await p.keyboard.press("k");
await p.keyboard.up("Control");
await p.waitForSelector("#goto[open]", { timeout: 5000 }).catch(() => {});
await p.keyboard.type("workout");
const gotoList = await p.$$eval("#goto-list li", (ls) => ls.map((l) => l.textContent));
check("Ctrl+K finds a playlist by name", gotoList.length === 1 && gotoList[0]!.startsWith("Workout"), gotoList);
await shot("goto");
await p.keyboard.press("Enter");
await sleep(800);
check("Enter opens it, the song list has the keyboard", (await text("#pl-head")).includes("Workout") && await p.evaluate(() => document.activeElement?.classList.contains("tl-body")), await text("#pl-head"));
await p.keyboard.down("Control");
await p.keyboard.press("k");
await p.keyboard.up("Control");
await p.waitForSelector("#goto[open]", { timeout: 5000 }).catch(() => {});
await p.keyboard.type("all mus");
await p.keyboard.press("Enter");
await sleep(800);
check("and back to All music", await p.$eval("#pl-head", (e) => (e as HTMLElement).hidden) && (await text("#libs li.sel")) === "All music" && await p.evaluate(() => document.activeElement?.classList.contains("tl-body")), await text("#libs li.sel"));
const indents = await p.evaluate(() => [document.querySelector("#libs li .x, #libs li"), document.querySelector("#playlists li .icon")].map((e) => Math.round(e!.getBoundingClientRect().left + (e!.matches("#libs li") ? parseFloat(getComputedStyle(e!).paddingLeft) : 0))));
check("Library lines up with the playlists", Math.abs(indents[0] - indents[1]) <= 2, indents);

// A library hidden from All music by its eye in the sidebar, and back.
const songsNow = async () => Number((await text("#count")).split(" ")[0].replace(/,/g, ""));
const allBefore = await songsNow();
const eyeOf = (name: string) => p.evaluate((name) => ([...document.querySelectorAll("#libs li")].find((li) => li.textContent === name)!.querySelector("button.eye") as HTMLElement).click(), name);
await eyeOf("Big");
await p.waitForFunction(() => [...document.querySelectorAll("#libs li.hidden")].some((li) => li.textContent === "Big"), { timeout: 5000 }).catch(() => {});
await sleep(1000);
const allHidden = await songsNow();
check("hiding Big takes its 150,000 songs out of All music", allBefore - allHidden === 150000, [allBefore, allHidden]);
check("and its eye is crossed out", await p.evaluate(() => [...document.querySelectorAll("#libs li")].find((li) => li.textContent === "Big")!.querySelector("button.eye")!.classList.contains("off")));
await shot("library-hidden");
await p.evaluate(() => ([...document.querySelectorAll("#libs li")].find((li) => li.textContent === "Big") as HTMLElement).click());
await sleep(1200);
check("it still opens on its own", (await songsNow()) === 150000, await text("#count"));
await eyeOf("Big"); // shown again, still looked at
await sleep(1200);
await eyeOf("Big"); // and hidden while looked at
await p.waitForFunction(() => document.querySelector("#libs li.sel")?.textContent === "All music", { timeout: 5000 }).catch(() => {});
await sleep(800);
check("hiding the library being looked at goes back to All music, without it", (await p.evaluate(() => document.querySelector("#libs li.sel")?.textContent)) === "All music" && (await songsNow()) === allHidden, await text("#count"));
await p.evaluate(() => ([...document.querySelectorAll("#libs li")].find((li) => li.textContent === "Big") as HTMLElement).click());
await sleep(1200);
// Hidden from the Manage pages too: Library health, the Inbox's choice.
await eyeOf("Music");
await p.evaluate(() => (document.querySelector('[data-page="health"]') as HTMLElement).click());
await p.waitForFunction(() => /All libraries but the hidden/.test(document.getElementById("health-library")!.textContent!), { timeout: 8000 }).catch(() => {});
const healthPick = await p.$$eval("#health-library option", (os) => os.map((o) => o.textContent));
check("Library health leaves hidden libraries out of All, and offers them by name", healthPick[0] === "All libraries but the hidden" && healthPick.includes("Music (hidden)") && healthPick.includes("Big (hidden)"), healthPick);
const healthSongs = await p.evaluate(async () => (await (await fetch("api/health/report")).json()).songs);
check("its report counts only the shown libraries", healthSongs < 20, healthSongs);
const inboxLibs = await p.evaluate(async () => (await (await fetch("api/inbox")).json()).libraries.map((l: { name: string; hidden: boolean }) => `${l.name}:${l.hidden}`));
check("the Inbox knows which libraries are hidden, to leave them out of its choice", inboxLibs.includes("Music:true") && inboxLibs.includes("Big:true") && inboxLibs.includes("Sets:false"), inboxLibs);
const scanAll = await p.evaluate(async () => (await fetch("api/scan", { method: "POST", headers: { "x-aoede": "1", "content-type": "application/json" }, body: "{}" })).status);
await sleep(1500);
const scanned = await p.evaluate(async () => (await (await fetch("api/scan")).json()).library);
check("Scan leaves hidden libraries out", scanAll === 202 && scanned !== "Music" && scanned !== "Big", { scanAll, scanned });
await eyeOf("Music");
await eyeOf("Big");
await p.evaluate(() => ([...document.querySelectorAll("#libs li")].find((li) => li.textContent === "All music") as HTMLElement).click());
await p.waitForFunction((n) => Number(document.getElementById("count")!.textContent!.split(" ")[0].replace(/,/g, "")) === n, { timeout: 15000 }, allBefore).catch(() => {});
check("shown again, it is back in All music", (await songsNow()) === allBefore, await text("#count"));

// I opens the editor (the default): Cancel shows the details, the next
// song opens in the editor again; the setting turns it off.
await p.evaluate(() => localStorage.removeItem("aoede.infoEdits"));
await p.keyboard.press("Escape").catch(() => {});
await p.evaluate(() => ([...document.querySelectorAll("#libs li")].find((li) => li.textContent === "Music") as HTMLElement).click());
await sleep(1000);
await p.click(".tl-row:not(.loading)");
await p.keyboard.press("i");
await p.waitForSelector("#info-details form.info-edit", { timeout: 5000 }).catch(() => {});
check("I opens straight into the editor", !!(await p.$("#info-details form.info-edit")) && await p.$eval("#info-edit", (b) => (b as HTMLElement).hidden) && !(await p.$eval("#info-lookup", (b) => (b as HTMLElement).hidden)), await text("#info-details"));
await shot("info-edit-first");
const footOrder = await p.$$eval("#info .dialog-foot button", (bs) => bs.filter((b) => (b as HTMLElement).offsetParent).map((b) => b.textContent));
check("Save and Cancel sit just left of Close", JSON.stringify(footOrder.slice(-3)) === '["Save…","Cancel","Close"]', footOrder);
await p.evaluate(() => ([...document.querySelectorAll("#info-actions button")].find((b) => b.textContent === "Cancel") as HTMLElement).click());
await p.waitForFunction(() => !document.querySelector("#info-details form.info-edit") && !(document.getElementById("info-edit") as HTMLElement).hidden, { timeout: 5000 }).catch(() => {});
check("Cancel shows the details as they are", !(await p.$("#info-details form.info-edit")), await text("#info-details"));
await p.keyboard.press("PageDown");
await p.waitForSelector("#info-details form.info-edit", { timeout: 5000 }).catch(() => {});
check("the next song opens in the editor again", !!(await p.$("#info-details form.info-edit")));
await p.keyboard.press("Escape");
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="editing"]') as HTMLElement).click());
await p.waitForSelector("#set-info-edits");
check("the setting shows it on", await p.$eval("#set-info-edits", (b) => (b as HTMLInputElement).checked));
await p.click("#set-info-edits");
await p.keyboard.press("Escape");
await p.click(".tl-row:not(.loading)");
await p.keyboard.press("i");
await p.waitForFunction(() => !document.getElementById("info")!.classList.contains("loading"), { timeout: 5000 }).catch(() => {});
await sleep(300);
check("turned off, I shows the details first", !(await p.$("#info-details form.info-edit")) && !(await p.$eval("#info-edit", (b) => (b as HTMLElement).hidden)));
await p.keyboard.press("Escape");

// Settings › Editing can keep the info window open after saving.
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="editing"]') as HTMLElement).click());
await p.waitForSelector("#set-reveal-saved");
check("showing the song after saving is on at first", await p.$eval("#set-reveal-saved", (b) => (b as HTMLInputElement).checked));
await p.click("#set-reveal-saved");
await p.keyboard.press("Escape");
await p.click(".tl-row:not(.loading)");
await p.keyboard.press("i");
await p.waitForFunction(() => !document.getElementById("info")!.classList.contains("loading"), { timeout: 5000 }).catch(() => {});
await p.click("#info-edit");
await p.waitForSelector("#info-details form.info-edit", { timeout: 5000 });
await setField("comment", "kept open");
await p.click('#info-actions button[type="submit"]');
await p.waitForSelector("#plan[open]", { timeout: 5000 });
await p.click("#plan-ok");
await p.waitForFunction(() => /Wrote the new details into 1 file/.test(document.getElementById("plan-text")!.textContent!), { timeout: 15000 }).catch(() => {});
await p.click("#plan-cancel");
await sleep(800);
check("turned off, the info window stays open after saving", await p.$eval("#info", (d) => (d as HTMLDialogElement).open));
await p.keyboard.press("Escape");
await p.evaluate(() => localStorage.removeItem("aoede.revealSaved"));

// Manage › Trash: the kept originals of those edits, and emptying.
await p.click('[data-page="trash"]');
await p.waitForSelector("#trash-body .trash-bin", { timeout: 10000 }).catch(() => {});
const bin = await text("#trash-body");
check("Trash lists the kept originals", /Originals kept when details were edited/.test(bin) && /plan-/.test(await p.$eval("#trash-body", (b) => b.innerHTML)), bin.slice(0, 200));
check("and its size is beside it in the sidebar", /B$/.test(await text("#trash-n")), await text("#trash-n"));
await shot("trash");
await p.evaluate(() => ([...document.querySelectorAll("#trash-body .trash-bin button")].find((b) => b.textContent === "Empty…") as HTMLElement).click());
await p.waitForSelector("#ask[open]");
check("emptying says it cannot be undone", /cannot be undone/.test(await text("#ask-note")), await text("#ask-note"));
await p.click("#ask-ok");
await p.waitForFunction(() => /Deleted \d/.test(document.getElementById("trash-msg")!.textContent!), { timeout: 10000 }).catch(() => {});
check("Empty deletes it", /Deleted \d/.test(await text("#trash-msg")) && !(await p.$("#trash-body .trash-bin")), await text("#trash-msg"));
check("the music folder's trash is empty, the folder kept", Deno.readDirSync(`${OUT}/music/.aoede-trash`).toArray().length === 0);
await p.click('[data-page="libraries"]');

// Settings › Smart playlists: Mixes is built in, Unfinished keeps to it;
// Show takes one out of the sidebar; Edit rules… and Back to the default.
const smartSidebar = () => p.$$eval("#playlists li .name", (ns) => ns.map((n) => n.textContent));
check("Mixes is in the sidebar", (await smartSidebar()).includes("Mixes"), await smartSidebar());
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="smartlists"]') as HTMLElement).click());
await p.waitForSelector("#smartlists tbody tr");
const smartRows = await p.$$eval("#smartlists tbody tr", (rs) => rs.map((r) => r.children[0].textContent));
check("the tab lists the smart playlists", ["Mixes", "Unfinished", "Loved"].every((n) => smartRows.includes(n)), smartRows);
const unf = await p.evaluate(async () => (await (await fetch("api/playlists")).json()).find((x: any) => x.starter === "unfinished"));
const mix = await p.evaluate(async () => (await (await fetch("api/playlists")).json()).find((x: any) => x.starter === "mixes"));
check("Unfinished keeps to Mixes", JSON.stringify(unf.rules).includes(`"field":"playlist","op":"is","value":${mix.id}`), unf.rules);
const rowOf = (name: string) => p.evaluateHandle((n) => [...document.querySelectorAll("#smartlists tbody tr")].find((r) => r.children[0].textContent === n), name);
await (await rowOf("Loved")).asElement()!.$eval("input[type=checkbox]", (b) => (b as HTMLInputElement).click());
await p.waitForFunction(() => ![...document.querySelectorAll("#playlists li .name")].some((n) => n.textContent === "Loved"), { timeout: 5000 }).catch(() => {});
check("unticking Show takes it out of the sidebar", !(await smartSidebar()).includes("Loved"), await smartSidebar());
await shot("settings-smart");
await p.waitForSelector("#smartlists tbody tr");
await (await rowOf("Loved")).asElement()!.$eval("input[type=checkbox]", (b) => (b as HTMLInputElement).click());
await p.waitForFunction(() => [...document.querySelectorAll("#playlists li .name")].some((n) => n.textContent === "Loved"), { timeout: 5000 }).catch(() => {});
check("and ticking it puts it back", (await smartSidebar()).includes("Loved"));
await p.waitForSelector("#smartlists tbody tr");
await (await rowOf("Mixes")).asElement()!.$$eval("button", (bs) => (bs.find((b) => b.textContent === "Edit rules…") as HTMLElement).click());
await p.waitForSelector("#smart[open]");
const fieldsShown = await p.$$eval("#smart-rules .rule select[aria-label=Field]", (ss) => ss.map((s) => (s as HTMLSelectElement).value));
check("Edit rules… opens Mixes' rules: a mixes library, the length, genres", fieldsShown[0] === "library_kind" && fieldsShown.includes("minutes") && fieldsShown.includes("genre"), fieldsShown);
await p.$eval("#smart-rules .rule input[type=number]", (i) => { (i as HTMLInputElement).value = "45"; i.dispatchEvent(new Event("input", { bubbles: true })); });
await p.click("#smart-save");
await p.waitForFunction(() => !document.getElementById("smart")!.hasAttribute("open"), { timeout: 5000 }).catch(() => {});
const mix2 = await p.evaluate(async () => (await (await fetch("api/playlists")).json()).find((x: any) => x.starter === "mixes"));
check("the edited rules are kept", JSON.stringify(mix2.rules).includes('"value":45'), mix2.rules);
if (!(await p.$("#settings[open]"))) {
  await p.click("#settings-button");
  await p.evaluate(() => (document.querySelector('#settings [data-tab="smartlists"]') as HTMLElement).click());
}
await p.waitForSelector("#smartlists tbody tr");
await (await rowOf("Mixes")).asElement()!.$$eval("button", (bs) => (bs.find((b) => b.textContent === "Back to the default") as HTMLElement).click());
await p.waitForSelector("#ask[open]");
await p.click("#ask-ok");
await p.waitForFunction(() => /usual rules again/.test(document.getElementById("smartlists-msg")!.textContent!), { timeout: 5000 }).catch(() => {});
const mix3 = await p.evaluate(async () => (await (await fetch("api/playlists")).json()).find((x: any) => x.starter === "mixes"));
check("Back to the default gives Mixes its rules back", JSON.stringify(mix3.rules).includes('"value":20') && !JSON.stringify(mix3.rules).includes('"value":45'), mix3.rules);
await p.keyboard.press("Escape");

// Settings → Activity (admins): this browser, what it plays, the plays of late.
const someSong = await p.evaluate(async () => (await (await fetch("/api/tracks?limit=1&sort=title")).json()).rows[0]);
await p.evaluate((id) => fetch("/api/now", { method: "POST", headers: { "content-type": "application/json", "x-aoede": "1" }, body: JSON.stringify({ track: id, position: 61, paused: false }) }), someSong.id);
await p.click("#settings-button");
await p.evaluate(() => (document.querySelector('#settings [data-tab="activity"]') as HTMLElement).click());
await p.waitForFunction(() => /this browser/.test(document.getElementById("activity-devices")!.textContent!), { timeout: 5000 }).catch(() => {});
const devicesText = await text("#activity-devices");
check("Activity lists this browser and what it plays", devicesText.includes("(this browser)") && devicesText.includes(someSong.title) && devicesText.includes("1:01"), devicesText);
check("Activity lists the plays of late", (await p.$$("#activity-plays tbody tr")).length > 0, await text("#activity-plays"));
await p.keyboard.press("Escape");

// Dark mode.
await p.emulateMediaFeatures([{ name: "prefers-color-scheme", value: "dark" }]);
await p.evaluate(() => (document.querySelector('.side li') as HTMLElement).click());
await sleep(800);
await shot("albums-dark");

await browser.close();
console.log(failed ? `${failed} check(s) failed` : "all checks passed");
Deno.exit(failed ? 1 : 0);
