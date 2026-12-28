// Temporary: tries the new tab page on an already built APK.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
const [apk, shots] = process.argv.slice(2);
const app = "dev.oxbow.browser";
mkdirSync(shots, { recursive: true });
const adb = (...a) => execFileSync("adb", a, { encoding: "utf8", maxBuffer: 1 << 28 });
const shot = (n) => {
  writeFileSync(`${shots}/${n}.png`, execFileSync("adb", ["exec-out", "screencap", "-p"], { maxBuffer: 1 << 28 }));
  console.log(`SHOT ${n} ${execFileSync("convert", [`${shots}/${n}.png`, "-resize", "400x", "-quality", "60", "jpg:-"]).toString("base64")}`);
};
const tap = (text) => {
  adb("shell", "uiautomator", "dump", "/sdcard/ui.xml");
  const xml = adb("shell", "cat", "/sdcard/ui.xml");
  const m = new RegExp(`<node[^>]*(?:text|content-desc)="${text}[^>]*bounds="\\[(\\d+),(\\d+)\\]\\[(\\d+),(\\d+)\\]`).exec(xml);
  if (!m) return console.log("no", text, [...xml.matchAll(/(?:text|content-desc)="([^"]+)"/g)].map((x) => x[1]).join(" | "));
  adb("shell", "input", "tap", String((+m[1] + +m[3]) / 2), String((+m[2] + +m[4]) / 2));
};
const targets = async (n) => console.log(n, JSON.stringify((await (await fetch("http://127.0.0.1:9222/json")).json()).map((t) => [t.type, t.url, t.title])));
adb("root"); await sleep(3000); adb("wait-for-device");
adb("install", "-r", "-g", apk);
adb("shell", "settings", "put", "global", "hide_error_dialogs", "1");
adb("shell", "am", "force-stop", "com.google.android.apps.nexuslauncher");
adb("forward", "tcp:9222", "localabstract:chrome_devtools_remote");
const start = async (flags) => {
  adb("shell", "am", "force-stop", app);
  adb("shell", `echo 'chrome --disable-fre --no-first-run --no-default-browser-check ${flags}' > /data/local/tmp/chrome-command-line && chmod 644 /data/local/tmp/chrome-command-line`);
  adb("shell", "am", "start", "-n", `${app}/com.google.android.apps.chrome.Main`, "-a", "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER");
  await sleep(20000);
};
const step = async (name, f) => { try { await f(); } catch (e) { console.log("ERR", name, e.message); } };
adb("push", "android/tests/newtab-probe", "/data/local/tmp/newtab"); adb("shell", "chmod -R a+rX /data/local/tmp/newtab");
const on = "--load-extension=/data/local/tmp/newtab --enable-features=ChromeNativeUrlOverriding,AndroidBottomBar --disable-features=DisableLoadExtensionCommandLineSwitch,Glic";
await step("newtab", async () => {
  await start(on); shot("c-override-first"); await targets("first");
  await start(on); shot("d-override-second"); await targets("second");
  console.log(adb("shell", "cat", `/data/data/${app}/shared_prefs/${app}_preferences.xml`).split("\n").filter((l) => /OVERRID|BottomBar/i.test(l)).join("\n"));
  tap("New tab"); await sleep(5000); shot("e-new-tab"); await targets("new tab");
  tap("Search the web"); await sleep(1500); adb("shell", "input", "text", "oxbow"); await sleep(500); shot("f-typing"); adb("shell", "input", "keyevent", "66"); await sleep(5000); shot("g-search"); await targets("search");
  tap("New tab"); await sleep(4000); tap("Bookmarks"); await sleep(3000); shot("h-bookmarks"); await targets("bookmarks");
  tap("New tab"); await sleep(4000); tap("Settings"); await sleep(4000); shot("i-settings"); await targets("settings");
});
console.log(adb("logcat", "-d").split("\n").filter((l) => /FATAL|newtab|ebbnmeg/i.test(l)).slice(-20).join("\n"));
