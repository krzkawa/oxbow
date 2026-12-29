let n = 0;
const b = document.getElementById('b');
b.onclick = () => { b.textContent = `Count: ${++n}`; console.log('T popup.click=' + n); };
chrome.tabs.query({ active: true }, ([tab]) => { document.getElementById('t').textContent = tab.title; console.log('T popup.tab=' + tab.title); });
