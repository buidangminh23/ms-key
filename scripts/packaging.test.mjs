import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.join(path.dirname(fileURLToPath(import.meta.url)), '..');
const linuxOnly = { skip: process.platform !== 'linux' && 'needs a Linux userland' };

function sandbox(t) {
  const dir = mkdtempSync(path.join(tmpdir(), 'mskey-packaging-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  mkdirSync(path.join(dir, 'stubs'));
  return dir;
}

function script(file, body) {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, `#!/usr/bin/env bash\n${body}\n`);
  chmodSync(file, 0o755);
}

function stub(dir, name, body) {
  script(path.join(dir, 'stubs', name), `printf '%s\\n' "${name} $*" >> "${dir}/calls"\n${body}`);
}

function bash(dir, args, env = {}) {
  return spawnSync('bash', args, {
    encoding: 'utf8',
    env: { ...process.env, PATH: `${path.join(dir, 'stubs')}:${process.env.PATH}`, ...env },
  });
}

function calls(dir) {
  const file = path.join(dir, 'calls');
  return existsSync(file) ? readFileSync(file, 'utf8') : '';
}

function functionSource(file, name) {
  const source = readFileSync(path.join(ROOT, 'scripts', file), 'utf8');
  const match = new RegExp(`^${name}\\(\\) \\{\\n[\\s\\S]*?\\n\\}$`, 'm').exec(source);
  assert.ok(match, `${name} not found in ${file}`);
  return match[0];
}

function packageLinux(t, { fcitx5, skipBuild = true }) {
  const dir = sandbox(t);
  const release = path.join(dir, 'target', 'release');
  mkdirSync(release, { recursive: true });
  cpSync('/bin/true', path.join(release, 'mskey-linux'));
  writeFileSync(path.join(release, 'libmskey_ffi.a'), 'stale');
  stub(dir, 'cargo', 'exit 0');
  stub(dir, 'pkg-config', fcitx5 ? 'exit 0' : 'exit 1');
  stub(dir, 'cmake', `
if [ "$1" = "--install" ]; then
    install -Dm644 /bin/true "$DESTDIR/usr/lib/builder-triplet/fcitx5/mskey.so"
    install -Dm644 /dev/null "$DESTDIR/usr/share/fcitx5/addon/mskey.conf"
    install -Dm644 /dev/null "$DESTDIR/usr/share/fcitx5/inputmethod/mskey.conf"
fi`);
  const out = path.join(dir, 'out');
  const result = bash(dir, [path.join(ROOT, 'scripts', 'package-linux.sh'), out], {
    CARGO_TARGET_DIR: path.join(dir, 'target'),
    SKIP_BUILD: skipBuild ? '1' : '0',
    REQUIRE_FCITX5: '0',
  });
  assert.equal(result.status, 0, result.stderr);
  const deb = readdirSync(out).find((name) => name.endsWith('.deb'));
  const control = spawnSync('dpkg-deb', ['-f', path.join(out, deb)], { encoding: 'utf8' }).stdout;
  const tarball = readdirSync(out).find((name) => name.endsWith('.tar.gz'));
  assert.equal(spawnSync('tar', ['-xzf', path.join(out, tarball), '-C', dir]).status, 0);
  return { dir, control, unpacked: path.join(dir, tarball.replace(/\.tar\.gz$/, '')) };
}

test('the .deb declares its glibc requirement and only advertises what it ships', linuxOnly, (t) => {
  const plain = packageLinux(t, { fcitx5: false }).control;
  assert.match(plain, /^Depends: libc6 \(>= 2\.\d+(\.\d+)?\), /m);
  assert.doesNotMatch(plain, /fcitx5/i);
  const full = packageLinux(t, { fcitx5: true }).control;
  assert.match(full, /^Suggests: fcitx5$/m);
  assert.match(full, /^Recommends: xdotool, wtype, pkexec \| policykit-1$/m);
  assert.doesNotMatch(full, /^(Pre-Depends|Depends|Recommends): .*fcitx5/mi);
  assert.match(full, /IBus and Fcitx5/);
});

test('packaging rebuilds mskey-ffi even when an old library exists', linuxOnly, (t) => {
  const { dir } = packageLinux(t, { fcitx5: true, skipBuild: false });
  assert.match(calls(dir), /^cargo build --release -p mskey-ffi$/m);
});

test('a required Fcitx5 addon that cannot be built fails packaging', linuxOnly, (t) => {
  const dir = sandbox(t);
  mkdirSync(path.join(dir, 'target', 'release'), { recursive: true });
  cpSync('/bin/true', path.join(dir, 'target', 'release', 'mskey-linux'));
  stub(dir, 'pkg-config', 'exit 1');
  const result = bash(dir, [path.join(ROOT, 'scripts', 'package-linux.sh'), path.join(dir, 'out')], {
    CARGO_TARGET_DIR: path.join(dir, 'target'),
    SKIP_BUILD: '1',
    REQUIRE_FCITX5: '1',
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /REQUIRE_FCITX5=1/);
});

test('the tarball installer copies single files into this system\'s addon folder', linuxOnly, (t) => {
  const { dir, unpacked } = packageLinux(t, { fcitx5: true });
  stub(dir, 'sudo', '"$@"');
  stub(dir, 'fcitx5', 'exit 0');
  stub(dir, 'gtk-update-icon-cache', 'exit 0');
  const env = {
    PREFIX: path.join(dir, 'prefix'),
    IBUS_COMPONENT_DIR: path.join(dir, 'ibus'),
    APP_DIR: path.join(dir, 'apps'),
    FCITX5_ADDON_DIR: path.join(dir, 'addons'),
    FCITX5_DATA_DIR: path.join(dir, 'data'),
  };
  const result = bash(dir, [path.join(unpacked, 'install.sh')], env);
  assert.equal(result.status, 0, result.stderr);
  assert.ok(existsSync(path.join(dir, 'addons', 'mskey.so')));
  assert.ok(existsSync(path.join(dir, 'data', 'addon', 'mskey.conf')));
  assert.ok(existsSync(path.join(dir, 'data', 'inputmethod', 'mskey.conf')));
  assert.doesNotMatch(calls(dir), /^sudo cp /m);
  assert.equal(bash(dir, [path.join(unpacked, 'uninstall.sh')], { ...env, HOME: dir }).status, 0);
  assert.ok(!existsSync(path.join(dir, 'addons', 'mskey.so')));
});

test('the tarball installer finds the addon folder by itself and leaves it as it was', linuxOnly, (t) => {
  const { dir, unpacked } = packageLinux(t, { fcitx5: true });
  stub(dir, 'sudo', '"$@"');
  stub(dir, 'fcitx5', 'exit 0');
  stub(dir, 'gtk-update-icon-cache', 'exit 0');
  stub(dir, 'uname', 'echo fakearch');
  const run = (name, root) => bash(dir, [path.join(unpacked, name)], {
    HOME: dir,
    PREFIX: path.join(dir, 'prefix'),
    IBUS_COMPONENT_DIR: path.join(dir, 'ibus'),
    APP_DIR: path.join(dir, 'apps'),
    FCITX5_ADDON_DIR: '',
    FCITX5_DATA_DIR: path.join(dir, 'data'),
    FCITX5_SYSTEM_ROOT: root,
  });
  for (const layout of ['lib/fakearch-linux-gnu', 'lib64', 'lib']) {
    const root = path.join(dir, 'roots', layout.replaceAll('/', '-'));
    const addons = path.join(root, layout, 'fcitx5');
    mkdirSync(addons, { recursive: true });
    chmodSync(addons, 0o750);
    const installed = run('install.sh', root);
    assert.equal(installed.status, 0, installed.stderr);
    assert.ok(existsSync(path.join(addons, 'mskey.so')), layout);
    assert.equal(statSync(addons).mode & 0o777, 0o750);
    assert.equal(run('uninstall.sh', root).status, 0);
    assert.ok(!existsSync(path.join(addons, 'mskey.so')), layout);
  }
  const empty = path.join(dir, 'roots', 'empty');
  mkdirSync(empty, { recursive: true });
  const missing = run('install.sh', empty);
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /Fcitx5 addon was NOT installed/);
  assert.deepEqual(readdirSync(empty), []);
});

test('install-linux.sh needs no sudo for a private prefix and points the menu entry at it', linuxOnly, (t) => {
  const dir = sandbox(t);
  script(path.join(dir, 'target', 'release', 'mskey-linux'), 'echo "<component/>"');
  stub(dir, 'cargo', 'exit 0');
  stub(dir, 'pkg-config', '[ "$2" = "gtk+-3.0" ]');
  stub(dir, 'sudo', 'exit 1');
  stub(dir, 'gtk-update-icon-cache', 'exit 0');
  stub(dir, 'ibus', 'exit 0');
  stub(dir, 'pgrep', 'exit 1');
  const prefix = path.join(dir, 'my prefix & co');
  const result = bash(dir, [path.join(ROOT, 'scripts', 'install-linux.sh')], {
    CARGO_TARGET_DIR: path.join(dir, 'target'),
    PREFIX: prefix,
    IBUS_COMPONENT_DIR: path.join(dir, 'ibus'),
    APP_DIR: path.join(dir, 'apps'),
  });
  assert.equal(result.status, 0, result.stderr);
  assert.doesNotMatch(calls(dir), /^sudo /m);
  const entry = readFileSync(path.join(dir, 'apps', 'mskey.desktop'), 'utf8');
  assert.ok(entry.includes(`Exec="${prefix}/bin/mskey-linux"\n`), entry);
});

test('the macOS installer compares the running path literally', linuxOnly, (t) => {
  const dir = sandbox(t);
  stub(dir, 'ps', 'printf "%s\\n" "/Users/a/Apps (test)+[1]/MSKey.app/Contents/MacOS/MSKey --show"');
  const check = `${functionSource('install-macos.sh', 'app_is_running')}\nset -euo pipefail\napp_is_running "$1"`;
  const run = (target) => bash(dir, ['-c', check, 'check', target]).status;
  assert.equal(run('/Users/a/Apps (test)+[1]/MSKey.app/Contents/MacOS/MSKey'), 0);
  assert.equal(run('/Applications/MSKey.app/Contents/MacOS/MSKey'), 1);
});

test('local signing repairs a setup that stopped half way', linuxOnly, (t) => {
  const dir = sandbox(t);
  const signing = path.join(dir, 'signing');
  mkdirSync(path.join(dir, 'MSKey.app'));
  stub(dir, 'codesign', 'exit 0');
  stub(dir, 'security', `
keychain="${signing}/mskey-signing.keychain-db"
case "$1" in
    create-keychain) : > "$keychain" ;;
    delete-keychain) rm -f "$keychain" "${dir}/certificate" ;;
    import) [ ! -e "${dir}/fail-import" ] || exit 1; : > "${dir}/certificate" ;;
    find-certificate) [ -e "${dir}/certificate" ] || exit 44; echo "SHA-1 hash: ABC123" ;;
esac`);
  const sign = () => bash(dir, [path.join(ROOT, 'scripts', 'macos-local-sign.sh'), path.join(dir, 'MSKey.app')], {
    MSKEY_SIGNING_DIR: signing,
  });
  const created = () => (calls(dir).match(/^security create-keychain /gm) ?? []).length;

  writeFileSync(path.join(dir, 'fail-import'), '');
  assert.notEqual(sign().status, 0);
  rmSync(path.join(dir, 'fail-import'));
  const repaired = sign();
  assert.equal(repaired.status, 0, repaired.stderr);
  assert.equal(created(), 2);

  rmSync(path.join(signing, 'ready'));
  assert.equal(sign().status, 0);
  assert.equal(sign().status, 0);
  assert.equal(created(), 2);
  assert.ok(existsSync(path.join(signing, 'ready')));
});
