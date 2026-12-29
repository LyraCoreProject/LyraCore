// Compare the V10 bytes before the Standalone resolves names or normalizes the schema.
const { readFileSync } = require("node:fs");
const [wasmPath, schemaPath] = process.argv.slice(2);
if (!wasmPath || !schemaPath) {
    throw new Error("usage: node scripts/compare-native-schema.cjs module.wasm native.bsatn");
}

const wasm = new WebAssembly.Module(readFileSync(wasmPath));
const output = [];
const imports = {};
for (const { module, name } of WebAssembly.Module.imports(wasm)) {
    const group = imports[module] ??= {};
    group[name] = name === "bytes_sink_write" ? (_, offset, length) => {
        const memory = instance.exports.memory.buffer;
        const size = new DataView(memory).getUint32(length, true);
        output.push(Buffer.from(new Uint8Array(memory, offset, size)));
        return 0;
    } : () => { throw new Error("unexpected schema import " + name); };
}

const instance = new WebAssembly.Instance(wasm, imports);
for (const name of Object.keys(instance.exports).sort()) {
    if (name.startsWith("__preinit__")) instance.exports[name]();
}
instance.exports.__describe_module__(1);
const reference = Buffer.concat(output);
const native = readFileSync(schemaPath);
if (!reference.equals(native)) {
    const difference = reference.findIndex((value, i) => value !== native[i]);
    throw new Error(`V10 differs at byte ${difference === -1 ? reference.length : difference}`);
}
console.log(`Identical V10 schema (${native.length} bytes)`);
