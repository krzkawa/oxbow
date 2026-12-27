export const $ = (id) => document.getElementById(id);

export function el(tag, props = {}, ...children) {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
}

/** The switch that turns a script on and off. */
export function toggle(script, put) {
  const box = el("input", { type: "checkbox", checked: script.enabled });
  box.setAttribute("aria-label", `Run ${script.meta.name}`);
  box.onchange = () => put({ ...script, enabled: box.checked });
  return box;
}

export function showMissingAccess() {
  if (chrome.userScripts) return;
  document.body.prepend(el("p", { className: "warn", textContent: "Userscripts are switched off for this extension. Open its details page and turn on “Allow User Scripts”." }));
}
