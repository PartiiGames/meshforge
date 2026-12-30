// scripts/release-clean.mjs on small stand-ins for programs and archives.
//   node --test scripts/test/release-clean.test.mjs
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('../release-clean.mjs', import.meta.url));
const dir = mkdtempSync(join(tmpdir(), 'release-clean-'));
after(() => rmSync(dir, { recursive: true }));

/** The exit status for a file with these bytes, on a machine with other folders than ours. */
function status(...parts) {
  const file = join(dir, 'x');
  writeFileSync(file, Buffer.concat(parts.map((p) => Buffer.from(p))));
  const env = { PATH: process.env.PATH, HOME: '/data/me', CARGO_HOME: '/data/crates', CARGO_TARGET_DIR: '/scratch/out/' };
  return spawnSync(process.execPath, [script, file], { env }).status;
}
const ELF = Buffer.from('\x7fELF\x02\x01\x01\0\0', 'latin1');
const PE = Buffer.from('MZ\x90\0\x03\0\0\0\0', 'latin1');
const wide = (s) => Buffer.from(s, 'utf16le');

test('paths of the machine that built it are found', () => {
  for (const p of [
    '/home/user/.cargo/registry/src/x/a.rs', // the usual places, run into the text before
    '/root/work/a.rs',
    '/Users/me/a.rs',
    '/opt/rust/registry/src/index/a.rs', // a cargo folder of another name
    '/data/me/a.rs', // its own
    '/scratch/out/release/build/x/out/a.rs',
    'c:\\users\\me\\a.rs',
    'D:/USERS/me/a.rs',
  ]) {
    assert.equal(status(ELF, `could not open${p}`), 1, p);
    assert.equal(status(PE, wide(p)), 1, `${p} in UTF-16`);
    assert.equal(status(PE, 'x', wide(p)), 1, `${p} in UTF-16 at an odd place`);
  }
});

test('what is no such path is not', () => {
  for (const p of ['/cargo/registry/src/index/a.rs', 'https://x.org/home/page', 'see http://x.org/a/Users/b', '/scratch/outer/a.rs', 'c:\\windows\\a']) {
    assert.equal(status(ELF, p), 0, p);
    assert.equal(status(PE, wide(p)), 0, `${p} in UTF-16`);
  }
});

test('a web address does not hide a path after it', () => {
  assert.equal(status(ELF, 'https://x.org/home/page\n/home/user/a.rs'), 1);
  assert.equal(status(ELF, 'https://x.org/home/page/home/user/.cargo/a.rs'), 1);
});

test('a file that is no program is not taken for a clean one', () => assert.equal(status('/home/page'), 2));
