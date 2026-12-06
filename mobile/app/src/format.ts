export function relativeTime(timestamp: string, now = Date.now()): string {
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return 'Unknown time';
  const seconds = Math.max(0, Math.floor((now - time) / 1000));
  if (seconds < 45) return 'Just now';
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  const days = Math.floor(hours / 24);
  return `${days} d ago`;
}

export function tokenRemaining(expiresAt: string, now = Date.now()): string {
  const milliseconds = Date.parse(expiresAt) - now;
  if (!Number.isFinite(milliseconds) || milliseconds <= 0) return 'Expired';
  const totalMinutes = Math.floor(milliseconds / 60_000);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  return hours > 0 ? `${hours} h ${minutes} min` : `${minutes} min`;
}

export function sessionStatusLabel(status: string): string {
  const labels: Record<string, string> = {
    starting: 'Starting', running: 'Running', idle: 'Idle', waiting: 'Needs you',
    exited: 'Ended', interrupted: 'Interrupted', error: 'Failed',
  };
  return labels[status] ?? status;
}
