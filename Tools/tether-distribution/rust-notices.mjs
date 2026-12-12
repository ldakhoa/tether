import { execFileSync } from 'node:child_process';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

// node rust-notices.mjs <Cargo.toml> [hub]: the notices of the crates in the standalone
// package, or with `hub` in the fleet hub's container image (hub/Dockerfile). Both carry the
// browser page's WebAssembly.
const [manifest, distribution = 'standalone'] = process.argv.slice(2);
const products = {
  standalone: ['aarch64-apple-darwin', ['tether-cli', 'tether-mcp', 'tether-ffi', 'tether-remote-ffi']],
  hub: ['x86_64-unknown-linux-gnu', ['tether-hub']],
}[distribution];
if (!products) {
  console.error('usage: node rust-notices.mjs <Cargo.toml> [hub]');
  process.exit(64);
}
const distributions = [products, ['wasm32-unknown-unknown', ['tether-remote-wasm']]];
const dependencies = new Map();

for (const [target, products] of distributions) {
  const metadata = JSON.parse(execFileSync('cargo', [
    'metadata', '--locked', '--format-version', '1', '--manifest-path', manifest, '--filter-platform', target,
  ], { encoding: 'utf8', maxBuffer: 10 * 1024 * 1024 }));
  const packages = new Map(metadata.packages.map(pkg => [pkg.id, pkg]));
  const nodes = new Map(metadata.resolve.nodes.map(node => [node.id, node]));
  const pending = metadata.workspace_members.filter(id => products.includes(packages.get(id).name));
  const seen = new Set();

  while (pending.length > 0) {
    const id = pending.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    const pkg = packages.get(id);
    if (pkg.source) dependencies.set(id, pkg);
    for (const dependency of nodes.get(id).deps) {
      if (dependency.dep_kinds.some(({ kind }) => kind === null)) pending.push(dependency.pkg);
    }
  }
}

// Code a crate carries from elsewhere under terms its own license files do not state.
const bundled = {
  'libsqlite3-sys': 'It contains SQLite (https://sqlite.org), whose authors have dedicated it to the public domain: https://sqlite.org/copyright.html',
};

const sorted = [...dependencies.values()].sort((a, b) =>
  a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
for (const pkg of sorted) {
  const directory = dirname(pkg.manifest_path);
  const files = new Set(readdirSync(directory, { withFileTypes: true })
    .filter(file => file.isFile() && /^(license|licence|copying|notice)([._-]|$)/i.test(file.name))
    .map(file => file.name).sort());
  if (pkg.license_file) files.add(pkg.license_file);
  console.log(`${pkg.name} ${pkg.version}${pkg.license ? ` (${pkg.license})` : ''}`);
  if (pkg.repository) console.log(pkg.repository);
  if (bundled[pkg.name]) console.log(bundled[pkg.name]);
  for (const file of files) {
    console.log(`\n${readFileSync(resolve(directory, file), 'utf8').trim()}`);
  }
  console.log('\n' + '-'.repeat(72) + '\n');
}
