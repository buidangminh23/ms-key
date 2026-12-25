import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { debInstallCommand, parseCliArgs, removeTempDir } from './cli.mjs';
import { sha256 } from './release.mjs';

const CLI = fileURLToPath(new URL('./cli.mjs', import.meta.url));
const ASSETS = [
  'MSKey-Setup-9.9.9-windows-x64.exe',
  'MSKey-9.9.9-windows-arm64-portable.zip',
  'MSKey-9.9.9-macos-universal.zip',
  'mskey_9.9.9_amd64.deb',
  'mskey_9.9.9_arm64.deb',
  'MSKey-9.9.9-linux-amd64.tar.gz',
  'MSKey-9.9.9-linux-arm64.tar.gz',
];

function runCli(args, { baseUrl = 'http://127.0.0.1:9', script = CLI } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [script, ...args], { env: { ...process.env, MSKEY_BASE_URL: baseUrl } });
    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk) => { stdout += chunk; });
    child.stderr.on('data', (chunk) => { stderr += chunk; });
    child.on('error', reject);
    child.on('close', (status) => resolve({ status, stdout, stderr }));
  });
}

test('unknown arguments stop before anything is downloaded', async () => {
  for (const args of [['--downlod', './out'], ['version'], ['--download'], ['--download='], ['-x'], ['--help=yes']]) {
    const result = await runCli(args);
    assert.equal(result.status, 1, args.join(' '));
    assert.match(result.stderr, /^MS Key: /);
    assert.doesNotMatch(result.stderr, /Downloading|Preparing/);
  }
});

test('both download forms select a folder', () => {
  assert.equal(parseCliArgs(['--download', './out']).download, './out');
  assert.equal(parseCliArgs(['--download=./out']).download, './out');
  assert.equal(parseCliArgs([]).download, undefined);
});

test('--download=<folder> only saves the verified asset', async () => {
  const body = Buffer.from('installer bytes');
  const sums = ASSETS.map((name) => `${sha256(body)}  ${name}\n`).join('');
  const server = createServer((request, response) => {
    response.end(request.url.endsWith('/SHA256SUMS') ? sums : body);
  });
  await new Promise((resolve) => { server.listen(0, '127.0.0.1', resolve); });
  const dir = mkdtempSync(path.join(tmpdir(), 'mskey-cli-test-'));
  try {
    const result = await runCli([`--download=${dir}`], { baseUrl: `http://127.0.0.1:${server.address().port}` });
    assert.equal(result.status, 0, result.stderr);
    const files = readdirSync(dir);
    assert.equal(files.length, 1);
    assert.ok(ASSETS.includes(files[0]));
    assert.deepEqual(readFileSync(path.join(dir, files[0])), body);
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});

test('the command still runs when started through a linked folder', async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'mskey-cli-link-'));
  const link = path.join(dir, 'npm');
  try {
    symlinkSync(path.dirname(CLI), link, 'junction');
    const result = await runCli(['--version'], { script: path.join(link, 'cli.mjs') });
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /^\d+\.\d+\.\d+/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('the Debian install uses sudo only for other users than root', () => {
  assert.deepEqual(debInstallCommand('/tmp/a.deb', 0), ['apt-get', 'install', '-y', '/tmp/a.deb']);
  assert.deepEqual(debInstallCommand('/tmp/a.deb', 1000), ['sudo', 'apt-get', 'install', '-y', '/tmp/a.deb']);
});

test('a locked temporary folder is reported without failing the install', () => {
  const warnings = [];
  removeTempDir('/tmp/mskey-x', () => { throw new Error('EPERM: locked'); }, (text) => warnings.push(text));
  assert.equal(warnings.length, 1);
  assert.match(warnings[0], /mskey-x.*EPERM: locked/);
});
