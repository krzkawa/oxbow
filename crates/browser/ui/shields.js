const API = "https://shields.oxbow.internal";

export const isSite = (url) => /^https?:/.test(url ?? "");

export async function state(url = "") {
  return (await fetch(`${API}/state?url=${encodeURIComponent(url)}`)).json();
}

export async function setEnabled(url, on) {
  const path = on ? "enable" : "disable";
  return (await fetch(`${API}/${path}?url=${encodeURIComponent(url)}`, { method: "POST" })).json();
}
