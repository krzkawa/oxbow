const shared = 'shared'; window.extGlobal = 1;
const T = (name, value) => console.log(`T ${name}=${typeof value === 'string' ? value : JSON.stringify(value)}`);
