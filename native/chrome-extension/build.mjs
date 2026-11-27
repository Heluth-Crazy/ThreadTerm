import {build} from 'esbuild';
import {readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {resolve} from 'node:path';
const directory = fileURLToPath(new URL('.', import.meta.url)), check = process.argv.includes('--check');
const platform = resolve(directory, 'agent-platform.js');
const hashLicense = await readFile(new URL('../../node_modules/@noble/hashes/LICENSE', import.meta.url), 'utf8');
for (const [entry, outfile, options] of [
  ['content.js', 'picker.js', {format:'iife'}],
  ['agent-worker.js', 'agent-bundle.js', {format:'esm', preserveSymlinks:true, banner:{js:'/*! @noble/hashes\n'+hashLicense.trim()+'\n*/'}, alias:{
    '@threadterm/protocol':resolve(directory,'../../protocol/browser.ts'),
    'node:crypto':platform, 'node:perf_hooks':platform}, inject:[platform],
    define:{'process.versions.electron':'undefined'}}],
]) {
  const result = await build({absWorkingDir:directory,entryPoints:[entry],outfile,bundle:true,
    platform:'browser',target:'chrome127',legalComments:'inline',write:!check,...options});
  if (check && (await readFile(resolve(directory,outfile),'utf8')).replaceAll('\r\n','\n') !== result.outputFiles[0].text.replaceAll('\r\n','\n'))
    throw Error('Stale ' + outfile + '. Run node native/chrome-extension/build.mjs.');
}
