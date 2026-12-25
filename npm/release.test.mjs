import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { download, fetchVerifiedAsset, manualInstallMessage, parseChecksums, pickAsset, sha256, targetKey } from './release.mjs';

const SUMS = [
  `${'a'.repeat(64)}  MSKey-0.1.0-linux-amd64.tar.gz`,
  `${'b'.repeat(64)}  MSKey-0.1.0-macos-universal.zip`,
  `${'c'.repeat(64)}  MSKey-0.1.0-windows-x64-portable.zip`,
  `${'d'.repeat(64)}  MSKey-Setup-0.1.0-windows-x64.exe`,
  `${'e'.repeat(64)}  install-macos.sh`,
  `${'f'.repeat(64)}  mskey_0.1.0_amd64.deb`,
  `${'0'.repeat(64)}  MSKey-0.1.0-linux-arm64.tar.gz`,
  `${'1'.repeat(64)}  mskey_0.1.0_arm64.deb`,
  `${'2'.repeat(64)}  mskey-cli-0.1.0-linux-arm64.tar.gz`,
].join('\r\n');

test('parses SHA256SUMS with CRLF line endings', () => {
  const sums = parseChecksums(`${SUMS}\r\n`);
  assert.equal(sums.size, 9);
  assert.equal(sums.get('install-macos.sh'), 'e'.repeat(64));
});

test('rejects malformed checksum lines', () => {
  assert.throws(() => parseChecksums('not-a-hash  file'), /Malformed/);
});

test('maps each platform to exactly one release asset', () => {
  const sums = parseChecksums(SUMS);
  assert.equal(pickAsset(sums, targetKey('win32', 'x64', false)).name, 'MSKey-Setup-0.1.0-windows-x64.exe');
  assert.equal(pickAsset(sums, targetKey('darwin', 'arm64', false)).name, 'MSKey-0.1.0-macos-universal.zip');
  assert.equal(pickAsset(sums, targetKey('darwin', 'x64', false)).name, 'MSKey-0.1.0-macos-universal.zip');
  assert.equal(pickAsset(sums, targetKey('linux', 'x64', true)).name, 'mskey_0.1.0_amd64.deb');
  assert.equal(pickAsset(sums, targetKey('linux', 'x64', false)).name, 'MSKey-0.1.0-linux-amd64.tar.gz');
  assert.equal(pickAsset(sums, targetKey('linux', 'arm64', true)).name, 'mskey_0.1.0_arm64.deb');
  assert.equal(pickAsset(sums, targetKey('linux', 'arm64', false)).name, 'MSKey-0.1.0-linux-arm64.tar.gz');
});

test('has no build for unsupported platforms', () => {
  assert.equal(targetKey('linux', 'riscv64', true), null);
  assert.equal(targetKey('linux', 'ia32', false), null);
  assert.equal(targetKey('win32', 'ia32', false), null);
  assert.equal(targetKey('freebsd', 'x64', false), null);
});

test('downloads the ARM64 portable zip but refuses to run it as an installer', async () => {
  const body = Buffer.from('portable zip');
  const name = 'MSKey-0.1.0-windows-arm64-portable.zip';
  const requested = [];
  const fetchImpl = async (url) => {
    const file = url.split('/').pop();
    requested.push(file);
    return new Response(file === name ? body : `${sha256(body)}  ${name}\n${'a'.repeat(64)}  mskey-cli-0.1.0-windows-arm64.zip\n`);
  };
  const key = targetKey('win32', 'arm64', false);
  assert.equal(key, 'win32-arm64');
  await assert.rejects(fetchVerifiedAsset(key, { baseUrl: 'https://example.test', fetchImpl }), /no installer for Windows on ARM64/);
  assert.deepEqual(requested, []);
  assert.match(manualInstallMessage(key), /releases\/latest, unzip it and run MSKey\.exe/);
  assert.doesNotMatch(manualInstallMessage(key), /--download/);
  const asset = await fetchVerifiedAsset(key, { baseUrl: 'https://example.test', fetchImpl, downloadOnly: true });
  assert.equal(asset.name, name);
  assert.equal(manualInstallMessage('win32-x64'), null);
});

test('AUR package pins the checksum of its release tarball', () => {
  const read = (file) => readFileSync(new URL(`../packaging/aur/${file}`, import.meta.url), 'utf8');
  const pinned = /^sha256sums=\('([0-9a-f]{64})'\)\r?$/m.exec(read('PKGBUILD'))?.[1];
  assert.ok(pinned, 'PKGBUILD must pin a SHA-256, not SKIP');
  assert.ok(read('.SRCINFO').includes(`sha256sums = ${pinned}`));
});

test('Scoop keeps the app and the CLI from overwriting each other', () => {
  const manifest = JSON.parse(readFileSync(new URL('../packaging/scoop/mskey.json', import.meta.url), 'utf8'));
  const folders = manifest.extract_to;
  for (const [arch, { url }] of Object.entries(manifest.architecture)) {
    assert.equal(folders?.length, url.length, arch);
    assert.equal(new Set(folders.map((folder) => folder.toLowerCase())).size, url.length, arch);
  }
  const shims = manifest.bin.map((entry) => [entry].flat());
  assert.deepEqual(shims, [['cli\\mskey.exe', 'mskey']]);
});

test('verifies the downloaded asset against SHA256SUMS', async () => {
  const body = Buffer.from('installer bytes');
  const files = {
    SHA256SUMS: `${sha256(body)}  mskey_0.1.0_amd64.deb\n`,
    'mskey_0.1.0_amd64.deb': body,
  };
  const fetchImpl = async (url) => {
    const name = url.split('/').pop();
    return name in files
      ? new Response(files[name])
      : new Response('missing', { status: 404 });
  };
  const asset = await fetchVerifiedAsset('linux-x64-deb', { baseUrl: 'https://example.test', fetchImpl });
  assert.equal(asset.name, 'mskey_0.1.0_amd64.deb');
  files['mskey_0.1.0_amd64.deb'] = Buffer.from('tampered');
  await assert.rejects(fetchVerifiedAsset('linux-x64-deb', { baseUrl: 'https://example.test', fetchImpl }), /Checksum mismatch/);
});

test('reports streamed bytes without changing downloaded data', async () => {
  const updates = [];
  const fetchImpl = async () => new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(new Uint8Array([1, 2]));
      controller.enqueue(new Uint8Array([3, 4, 5]));
      controller.close();
    },
  }), { headers: { 'content-length': '5' } });
  const data = await download('https://example.test/file', fetchImpl, (value) => updates.push(value));
  assert.deepEqual(data, Buffer.from([1, 2, 3, 4, 5]));
  assert.deepEqual(updates, [{ received: 0, total: 5 }, { received: 2, total: 5 }, { received: 5, total: 5 }]);
});

test('does not invent percentages for unknown or compressed lengths', async () => {
  for (const headers of [{}, { 'content-length': '10', 'content-encoding': 'gzip' }]) {
    const updates = [];
    await download('https://example.test/file', async () => new Response('data', { headers }), (value) => updates.push(value));
    assert.ok(updates.every((value) => value.total === null));
    assert.equal(updates.at(-1).received, 4);
  }
});

test('rejects interrupted response streams', async () => {
  await assert.rejects(download('https://example.test/file', async () => new Response(new ReadableStream({
    pull(controller) { controller.error(new Error('connection lost')); },
  }))), /connection lost/);
});
