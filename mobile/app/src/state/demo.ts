import type { RemoteSession } from '../api/contracts.ts';

const demoNow = Date.now();
const timestamp = (minutesAgo: number) => new Date(demoNow - minutesAgo * 60_000).toISOString();

export const demoSessions: RemoteSession[] = [
  {
    id: 'demo-session-1',
    title: 'Migration script dry-run',
    provider: 'kimi',
    status: 'waiting',
    createdAt: timestamp(15),
    updatedAt: timestamp(1),
    projectId: 'demo-project',
  },
  {
    id: 'demo-session-2',
    title: 'Refactor payment retries',
    provider: 'claude',
    status: 'running',
    createdAt: timestamp(24),
    updatedAt: timestamp(2),
    projectId: 'demo-project',
  },
  {
    id: 'demo-session-3',
    title: 'Add localization tests',
    provider: 'codex',
    status: 'idle',
    createdAt: timestamp(45),
    updatedAt: timestamp(4),
  },
];
