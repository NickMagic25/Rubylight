import type { Metadata } from '../../lib/api';

const SYSTEM = { windows: 'Windows', linux: 'Linux', macos: 'macOS' } as const;

/**
 * GitHub's form for a problem with what this PC knows already filled in: the version, its system and
 * graphics cards (docs/privacy.md). The rest is the player's to write and to submit. The names are
 * the fields' ids in `.github/ISSUE_TEMPLATE/bug-report.yml`.
 */
export function reportUrl(metadata: Metadata | null): string {
  const form = new URLSearchParams({ template: 'bug-report.yml' });
  if (metadata) {
    form.set('version', metadata.version);
    form.set('pc', [SYSTEM[metadata.platform], ...new Set((metadata.gpus ?? []).map((gpu) => gpu.name))].join(', '));
  }
  return `https://github.com/RamazanKara/Rubylight/issues/new?${form}`;
}
