// The release folder the runtime tests run against: $MESHFORGE_DIST, else
// the newest folder under dist/partii/meshforge (scripts/partii-release.sh).
import { readdirSync, statSync } from 'node:fs';
import { resolve } from 'node:path';

export function distDir(root) {
  if (process.env.MESHFORGE_DIST) return resolve(root, process.env.MESHFORGE_DIST) + '/';
  const base = resolve(root, 'dist/partii/meshforge');
  let vers = [];
  try {
    vers = readdirSync(base).filter((d) => statSync(`${base}/${d}`).isDirectory());
  } catch {}
  if (!vers.length) throw new Error('no release folder: run scripts/partii-release.sh <ver> first');
  vers.sort((a, b) => statSync(`${base}/${b}`).mtimeMs - statSync(`${base}/${a}`).mtimeMs);
  return `${base}/${vers[0]}/`;
}
