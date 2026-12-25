#!/usr/bin/env node
import { readFileSync, realpathSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { gunzipSync } from 'node:zlib';
import { REPO, download, sha256 } from '../npm/release.mjs';

const AUR_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'packaging', 'aur');
const HELP = `Update packaging/aur/PKGBUILD and .SRCINFO for a released tag

Usage:
  node scripts/update-aur-checksums.mjs <tag> [--archive <file>] [--dir <folder>]

Options:
  --archive <file>  Hash this copy of the tag archive instead of downloading it
  --dir <folder>    Folder with PKGBUILD and .SRCINFO (default: packaging/aur)
  -h, --help
`;

export function versionOfTag(tag) {
  const match = /^v?(\d+\.\d+\.\d+)$/.exec(tag ?? '');
  if (!match) throw new Error(`Expected a release tag such as v1.2.3, got '${tag ?? ''}'`);
  return match[1];
}

export function archiveUrl(version) {
  return `https://github.com/${REPO}/archive/refs/tags/v${version}.tar.gz`;
}

export function archiveHash(archive, version) {
  let unpacked;
  try {
    unpacked = gunzipSync(archive);
  } catch (error) {
    throw new Error(`The tag archive is not a gzip file (${error.message})`);
  }
  const root = `ms-key-${version}/`;
  if (!unpacked.includes(root)) throw new Error(`The tag archive does not contain ${root}`);
  return sha256(archive);
}

function setField(text, file, pattern, value) {
  const found = text.match(new RegExp(pattern, 'gm')) ?? [];
  if (found.length !== 1) throw new Error(`Expected one match for ${pattern} in ${file}, found ${found.length}`);
  return text.replace(new RegExp(pattern, 'm'), (_, before, _old, after) => `${before}${value}${after}`);
}

function readField(text, file, pattern) {
  const match = new RegExp(pattern, 'm').exec(text);
  if (!match) throw new Error(`No match for ${pattern} in ${file}`);
  return match[2];
}

export function updateManifests({ pkgbuild, srcinfo }, version, hash) {
  const isNewVersion = readField(pkgbuild, 'PKGBUILD', '^(pkgver=)(\\S+)()$') !== version;
  const pkgrel = isNewVersion ? '1' : readField(pkgbuild, 'PKGBUILD', '^(pkgrel=)(\\S+)()$');
  const source = `mskey-${version}.tar.gz::${archiveUrl(version)}`;
  const apply = (text, file, fields) => fields.reduce((result, [pattern, value]) => setField(result, file, pattern, value), text);
  return {
    pkgbuild: apply(pkgbuild, 'PKGBUILD', [
      ['^(pkgver=)(\\S+)()$', version],
      ['^(pkgrel=)(\\S+)()$', pkgrel],
      ["^(sha256sums=\\(')([0-9a-f]{64})('\\))$", hash],
    ]),
    srcinfo: apply(srcinfo, '.SRCINFO', [
      ['^(\\s*pkgver = )(\\S+)()$', version],
      ['^(\\s*pkgrel = )(\\S+)()$', pkgrel],
      ['^(\\s*source = )(\\S+)()$', source],
      ['^(\\s*sha256sums = )([0-9a-f]{64})()$', hash],
    ]),
  };
}

async function main(argv) {
  const { values, positionals } = parseArgs({
    args: argv,
    options: {
      archive: { type: 'string' },
      dir: { type: 'string', default: AUR_DIR },
      help: { type: 'boolean', short: 'h' },
    },
    allowPositionals: true,
  });
  if (values.help) return void process.stdout.write(HELP);
  if (positionals.length !== 1) throw new Error('Expected exactly one release tag; see --help');
  const version = versionOfTag(positionals[0]);
  const archive = values.archive === undefined ? await download(archiveUrl(version)) : readFileSync(values.archive);
  const hash = archiveHash(archive, version);
  const files = { pkgbuild: path.join(values.dir, 'PKGBUILD'), srcinfo: path.join(values.dir, '.SRCINFO') };
  const updated = updateManifests({
    pkgbuild: readFileSync(files.pkgbuild, 'utf8'),
    srcinfo: readFileSync(files.srcinfo, 'utf8'),
  }, version, hash);
  writeFileSync(files.pkgbuild, updated.pkgbuild);
  writeFileSync(files.srcinfo, updated.srcinfo);
  console.log(`v${version} sha256 ${hash}`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(`update-aur-checksums: ${error.message}`);
    process.exit(1);
  });
}
