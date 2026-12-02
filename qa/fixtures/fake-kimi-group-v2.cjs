// Deterministic QA-only Kimi ACP fixture for native group-chat v2.
// It is offline and exposes its complete initial configOptions catalogue.
const { createInterface } = require('node:readline');
const { randomUUID } = require('node:crypto');
const { mkdirSync, readFileSync, writeFileSync } = require('node:fs');
const { join } = require('node:path');

if (process.argv.includes('--version')) {
  process.stdout.write('qa-group-v2-kimi 1.0.0\n');
  process.exit(0);
}

let sessionId = `qa-group-v2-kimi-${randomUUID()}`;
let model = 'kimi-k2.5';
let effort = 'balanced';
function stateFile() {
  const home = process.env.KIMI_CODE_HOME;
  if (home && /^qa-group-v2-kimi-[a-f0-9-]+$/.test(sessionId)) return join(home, `${sessionId}.json`);
}
function restore(id) {
  if (typeof id === 'string' && /^qa-group-v2-kimi-[a-f0-9-]+$/.test(id)) sessionId = id;
  const file = stateFile();
  if (!file) return;
  try { ({ model, effort } = JSON.parse(readFileSync(file, 'utf8'))); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
}
function save() {
  const file = stateFile();
  if (!file) return;
  mkdirSync(process.env.KIMI_CODE_HOME, { recursive: true });
  writeFileSync(file, JSON.stringify({ model, effort }));
}
const option = (configId, name, currentValue, options) => ({ configId, name, currentValue, options });
const options = () => [
  option('model', 'Model', model, [
    { value: 'kimi-k2.5', name: 'Kimi K2.5', description: 'Balanced coding model' },
    { value: 'kimi-k2.5-fast', name: 'Kimi K2.5 Fast', description: 'Faster responses' },
  ]),
  option('effort', 'Effort', effort, [
    { value: 'balanced', name: 'Balanced', description: 'Everyday reasoning' },
    { value: 'high', name: 'High', description: 'More deliberate reasoning' },
  ]),
];
const reply = (id, result) => process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', id, result })}\n`);
const update = () => process.stdout.write(`${JSON.stringify({
  jsonrpc: '2.0', method: 'session/update', params: { sessionId, update: { sessionUpdate: 'config_options_update', configOptions: options() } },
})}\n`);

createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  if (!line.trim()) return;
  const request = JSON.parse(line);
  if (request.id === undefined) return;
  const { id, method, params = {} } = request;
  if (method === 'initialize') return reply(id, {
    protocolVersion: 1,
    agentCapabilities: { sessionCapabilities: { list: {}, load: {}, resume: {} } },
  });
  if (method === 'initialized') return;
  if (method === 'session/load' || method === 'session/resume') restore(params.sessionId);
  if (['session/new', 'session/load', 'session/resume'].includes(method)) return reply(id, { sessionId, configOptions: options() });
  if (method === 'session/list') return reply(id, { sessions: [{ sessionId, title: 'QA Kimi Group V2' }] });
  if (method === 'session/set_config_option') {
    if (params.configId === 'model' && options()[0].options.some(item => item.value === params.value)) model = params.value;
    if (params.configId === 'effort' && options()[1].options.some(item => item.value === params.value)) effort = params.value;
    save();
    update();
    return reply(id, { configOptions: options() });
  }
  if (method === 'session/prompt') {
    process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', method: 'session/update',
      params: { sessionId, update: { sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: 'Offline Kimi fixture reply.' } } } })}\n`);
    return reply(id, { stopReason: 'end_turn' });
  }
  if (method === 'session/cancel') return reply(id, {});
  reply(id, { error: { code: -32601, message: `Unexpected QA request: ${method}` } });
});
