// Deterministic QA-only Codex app-server for the native group-chat v2 flow.
// It never contacts a provider. Its catalogue deliberately covers the two-tier
// speed picker and an effort picker required by the private-desktop probe.
const { createInterface } = require('node:readline');
const { randomUUID } = require('node:crypto');
const { mkdirSync, readFileSync, writeFileSync } = require('node:fs');
const { join } = require('node:path');

if (process.argv.includes('--version')) {
  process.stdout.write('qa-group-v2-codex 1.0.0\n');
  process.exit(0);
}
if (process.argv.includes('login') && process.argv.includes('status')) {
  process.stdout.write('Authenticated as QA fixture\n');
  process.exit(0);
}

let threadId = `qa-group-v2-codex-${randomUUID()}`;
const settings = {
  model: 'gpt-6.2-sol',
  reasoningEffort: 'medium',
  serviceTier: null,
  approvalPolicy: 'on-request',
  sandboxPolicy: { type: 'workspaceWrite', networkAccess: false, writableRoots: [] },
};
const models = [
  {
    id: 'gpt-6.2-sol',
    displayName: 'GPT-6.2 Sol',
    isDefault: true,
    defaultReasoningEffort: 'medium',
    supportedReasoningEfforts: [{ reasoningEffort: 'low' }, { reasoningEffort: 'medium' }, { reasoningEffort: 'high' }],
    serviceTiers: [
      { id: 'priority', name: 'Fast', description: '2x speed' },
      { id: 'ultrafast', name: 'Ultrafast', description: 'Fastest available speed' },
    ],
  },
  {
    id: 'gpt-6.1-sol',
    displayName: 'GPT-6.1 Sol',
    defaultReasoningEffort: 'medium',
    supportedReasoningEfforts: [{ reasoningEffort: 'medium' }, { reasoningEffort: 'high' }],
    serviceTiers: [{ id: 'priority', name: 'Fast', description: '2x speed' }],
  },
];

function stateFile() {
  const home = process.env.CODEX_HOME;
  if (home && /^qa-group-v2-codex-[a-f0-9-]+$/.test(threadId)) return join(home, `${threadId}.json`);
}
function restore(id) {
  if (typeof id === 'string' && /^qa-group-v2-codex-[a-f0-9-]+$/.test(id)) threadId = id;
  const file = stateFile();
  if (!file) return;
  try { Object.assign(settings, JSON.parse(readFileSync(file, 'utf8'))); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
}
function save() {
  const file = stateFile();
  if (!file) return;
  mkdirSync(process.env.CODEX_HOME, { recursive: true });
  writeFileSync(file, JSON.stringify(settings));
}
let pending;
function write(value) { process.stdout.write(`${JSON.stringify(value)}\n`); }
function result(id, value) { write({ id, result: value }); }
function thread() { return { id: threadId, cwd: process.env.THREADTERM_QA_GROUP_V2_CWD, ...settings }; }
function snapshot() { return { thread: thread(), threadSettings: settings, model: settings.model, reasoningEffort: settings.reasoningEffort }; }
function update(params) {
  if (typeof params.model === 'string' && models.some(model => model.id === params.model)) settings.model = params.model;
  if (typeof params.effort === 'string') settings.reasoningEffort = params.effort;
  if ('serviceTier' in params) settings.serviceTier = params.serviceTier;
  if (typeof params.approvalPolicy === 'string') settings.approvalPolicy = params.approvalPolicy;
  if (params.sandboxPolicy && typeof params.sandboxPolicy === 'object') settings.sandboxPolicy = params.sandboxPolicy;
}

createInterface({ input: process.stdin, crlfDelay: Infinity }).on('line', line => {
  if (!line.trim()) return;
  const request = JSON.parse(line);
  const { id, method, params = {} } = request;
  if (id === undefined) return;
  if (method === 'initialize') return result(id, { capabilities: {} });
  if (method === 'account/read') return result(id, { account: { type: 'chatgpt' }, requiresOpenaiAuth: false });
  if (method === 'account/rateLimits/read' || method === 'skills/list') return result(id, { data: [] });
  if (method === 'model/list') return result(id, { data: models });
  if (method === 'thread/resume') restore(params.threadId);
  if (method === 'thread/start' || method === 'thread/resume' || method === 'thread/read') return result(id, snapshot());
  if (method === 'thread/settings/update') {
    update(params);
    save();
    write({ method: 'thread/settings/updated', params: { threadId, threadSettings: settings } });
    return result(id, { threadSettings: settings });
  }
  if (method === 'turn/start') {
    const turnId = randomUUID();
    const item = { id: randomUUID(), type: 'agentMessage', text: 'Offline Codex fixture reply.' };
    result(id, { turn: { id: turnId, status: 'inProgress' } });
    write({ method: 'turn/started', params: { threadId, turn: { id: turnId, status: 'inProgress' } } });
    pending = setTimeout(() => {
      write({ method: 'item/completed', params: { threadId, turnId, item } });
      write({ method: 'turn/completed', params: { threadId, turn: { id: turnId, status: 'completed' } } });
    }, 25_000);
    return;
  }
  if (method === 'turn/interrupt') {
    clearTimeout(pending);
    return result(id, {});
  }
  write({ id, error: { code: -32601, message: `Unexpected QA request: ${method}` } });
});
