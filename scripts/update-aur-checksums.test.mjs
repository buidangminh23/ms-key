import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const SCRIPT = path.join(ROOT, 'scripts', 'update-aur-checksums.mjs');

function workspace(t) {
  const dir = mkdtempSync(path.join(tmpdir(), 'mskey-aur-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  for (const name of ['PKGBUILD', '.SRCINFO']) cpSync(path.join(ROOT, 'packaging', 'aur', name), path.join(dir, name));
  const archive = (version) => {
    const file = path.join(dir, 'tag.tar.gz');
    const header = Buffer.alloc(1024);
    header.write(`ms-key-${version}/`);
    const data = gzipSync(header);
    writeFileSync(file, data);
    return { file, hash: createHash('sha256').update(data).digest('hex') };
  };
  const read = () => ['PKGBUILD', '.SRCINFO'].map((name) => readFileSync(path.join(dir, name), 'utf8'));
  const run = (...args) => spawnSync(process.execPath, [SCRIPT, ...args, '--dir', dir], { encoding: 'utf8' });
  return { dir, archive, read, run };
}

test('a released tag updates the version, source and hash of both AUR files', (t) => {
  const { archive, read, run } = workspace(t);
  const [oldPkgbuild, oldSrcinfo] = read();
  const { file, hash } = archive('98.7.6');
  const result = run('v98.7.6', '--archive', file);
  assert.equal(result.status, 0, result.stderr);
  const [pkgbuild, srcinfo] = read();
  assert.match(pkgbuild, /^pkgver=98\.7\.6$/m);
  assert.match(pkgbuild, /^pkgrel=1$/m);
  assert.ok(pkgbuild.includes(`\nsha256sums=('${hash}')\n`));
  assert.match(srcinfo, /^\tpkgver = 98\.7\.6$/m);
  assert.ok(srcinfo.includes('\n\tsource = mskey-98.7.6.tar.gz::https://github.com/buidangminh23/ms-key/archive/refs/tags/v98.7.6.tar.gz\n'));
  assert.ok(srcinfo.includes(`\n\tsha256sums = ${hash}\n`));

  const changed = (before, after) => after.split('\n').filter((line, index) => line !== before.split('\n')[index]).length;
  assert.equal(changed(oldPkgbuild, pkgbuild), 2);
  assert.equal(changed(oldSrcinfo, srcinfo), 3);
});

test('the same version keeps its package release number', (t) => {
  const { dir, archive, read, run } = workspace(t);
  const version = /^pkgver=(.+)$/m.exec(read()[0])[1];
  for (const [name, from, to] of [['PKGBUILD', /^pkgrel=.+$/m, 'pkgrel=3'], ['.SRCINFO', /^\tpkgrel = .+$/m, '\tpkgrel = 3']]) {
    const file = path.join(dir, name);
    writeFileSync(file, readFileSync(file, 'utf8').replace(from, to));
  }
  const { file, hash } = archive(version);
  assert.equal(run(version, '--archive', file).status, 0);
  const [pkgbuild, srcinfo] = read();
  assert.match(pkgbuild, /^pkgrel=3$/m);
  assert.match(srcinfo, /^\tpkgrel = 3$/m);
  assert.ok(pkgbuild.includes(hash) && srcinfo.includes(hash));
});

test('a wrong tag, archive or manifest changes nothing', (t) => {
  const { dir, archive, read, run } = workspace(t);
  const { file } = archive('98.7.6');
  const page = path.join(dir, 'page.html');
  writeFileSync(page, '<html></html>');
  const before = read();
  for (const [args, reason] of [
    [['main', '--archive', file], /Expected a release tag/],
    [['--archive', file], /exactly one release tag/],
    [['v98.7.5', '--archive', file], /does not contain ms-key-98\.7\.5\//],
    [['v98.7.6', '--archive', page], /not a gzip file/],
  ]) {
    const result = run(...args);
    assert.equal(result.status, 1);
    assert.match(result.stderr, reason);
    assert.deepEqual(read(), before);
  }
  const srcinfo = path.join(dir, '.SRCINFO');
  writeFileSync(srcinfo, before[1].replace(/^\tsha256sums = .+\n/m, ''));
  const damaged = read();
  const result = run('v98.7.6', '--archive', file);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /in \.SRCINFO, found 0/);
  assert.deepEqual(read(), damaged);
});
