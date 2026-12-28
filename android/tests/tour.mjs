// Takes pictures of Oxbow's main screens, as a new user sees them.
// Usage: node android/tests/tour.mjs <apk> <screenshot folder>
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [apk, shots] = process.argv.slice(2);
const app = "dev.oxbow.browser";
mkdirSync(shots, { recursive: true });
const adb = (...args) => execFileSync("adb", args, { encoding: "utf8", maxBuffer: 1 << 28 });
const shot = (name) => {
  const file = join(shots, `${name}.png`);
  writeFileSync(file, execFileSync("adb", ["exec-out", "screencap", "-p"], { maxBuffer: 1 << 28 }));
  if (process.env.SHOTS_IN_LOG) console.log(`SHOT ${name} ${execFileSync("convert", [file, "-resize", "400x", "-quality", "60", "jpg:-"]).toString("base64")}`);
};
const nodes = () => {
  adb("shell", "uiautomator", "dump", "/sdcard/ui.xml");
  return [...adb("shell", "cat", "/sdcard/ui.xml").matchAll(/<node [^>]*>/g)].map(([n]) => ({
    text: /text="([^"]*)"/.exec(n)[1] || /content-desc="([^"]*)"/.exec(n)[1],
    box: /bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"/.exec(n).slice(1).map(Number),
  })).filter((n) => n.text);
};
const texts = (name) => console.log(`${name}: ${nodes().map((n) => n.text).join(" | ")}`);
const tap = (...names) => {
  const all = nodes();
  const node = names.map((name) => all.find((n) => n.text.startsWith(name))).find(Boolean);
  if (!node) return console.log(`     no ${names} among: ${all.map((n) => n.text).join(" | ")}`);
  const [x1, y1, x2, y2] = node.box;
  adb("shell", "input", "tap", String((x1 + x2) / 2), String((y1 + y2) / 2));
};
const back = () => adb("shell", "input", "keyevent", "BACK");
const start = (...extra) => adb("shell", "am", "start", "-n", `${app}/com.google.android.apps.chrome.Main`, ...extra);
const look = async (name, wait = 4000) => {
  await sleep(wait);
  shot(name);
  try { texts(name); } catch (e) { console.log(name, e.message); }
};

adb("root");
await sleep(3000);
adb("wait-for-device");
adb("install", "-r", apk);
adb("shell", "settings", "put", "global", "hide_error_dialogs", "1");
adb("shell", "rm", "-f", "/data/local/tmp/chrome-command-line");
start("-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER");
await look("01-first", 20000);
for (let i = 2; i < 6 && !nodes().some((n) => n.text.startsWith("Shields")); i++) {
  tap("Use without an account", "Stay signed out", "No thanks", "Accept", "Skip", "Not now", "Continue", "Got it");
  await look(`0${i}-next`);
}
tap("Customize and control");
await look("10-menu");
adb("shell", "input", "swipe", "700", "1800", "700", "800", "300");
await look("11-menu-more", 1500);
tap("Settings");
for (const n of [12, 13, 14]) {
  await look(`${n}-settings`, 3000);
  if (n < 14) adb("shell", "input", "swipe", "500", "1800", "500", "500", "300");
}
tap("About");
await look("15-about", 3000);
back();
await sleep(1000);
back();
await sleep(1500);
tap("Bookmarks");
await look("16-bookmarks", 3000);
back();
start("-a", "android.intent.action.VIEW", "-d", "chrome://version");
await look("17-version", 5000);
start("-a", "android.intent.action.VIEW", "-d", "chrome://extensions");
await look("18-extensions-page", 5000);
start("-a", "android.intent.action.VIEW", "-d", "https://en.wikipedia.org/wiki/Oxbow_lake");
await look("20-page", 12000);
tap("Shields");
await look("21-shields", 2000);
back();
await sleep(1000);
tap("Extensions");
await look("22-extensions", 2000);
back();
tap("See ");
await look("23-tabs", 3000);
back();
start("-a", "android.intent.action.VIEW", "-d", "https://no-such-site.invalid/");
await look("24-error", 6000);
adb("shell", "cmd", "uimode", "night", "yes");
await look("25-dark", 6000);
adb("shell", "input", "keyevent", "HOME");
adb("shell", "input", "swipe", "500", "1800", "500", "400", "300");
await look("30-launcher", 4000);
