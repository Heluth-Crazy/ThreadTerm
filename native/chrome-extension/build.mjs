import { build } from 'esbuild';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
const check=process.argv.includes('--check');
const result=await build({absWorkingDir:fileURLToPath(new URL('.',import.meta.url)), entryPoints:['content.js'], outfile:'picker.js', bundle:true, format:'iife', platform:'browser', target:'chrome127', legalComments:'none',write:!check});
if(check && (await readFile(new URL('picker.js',import.meta.url),'utf8')).replaceAll('\r\n','\n')!==result.outputFiles[0].text.replaceAll('\r\n','\n')) {
  throw new Error('Chrome picker is stale. Run node native/chrome-extension/build.mjs.');
}
