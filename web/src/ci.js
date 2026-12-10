// Pure helpers for the CI/CD pages (spec §10): schedules, pipeline graph, test reports,
// environments and artifacts. No imports, so scripts/selftest.mjs can load it in Node.

export const CRON_PRESETS = [
  { value: 'daily', text: 'Every day (at 00:00)', cron: '0 0 * * *' },
  { value: 'weekly', text: 'Every week (Sunday at 00:00)', cron: '0 0 * * 0' },
  { value: 'monthly', text: 'Every month (day 1 at 00:00)', cron: '0 0 1 * *' },
];

// The preset value of a cron expression, else 'custom'.
export function cronPreset(cron) {
  const c = String(cron || '').trim().split(/\s+/).join(' ');
  const p = CRON_PRESETS.find((x) => x.cron === c);
  return p ? p.value : 'custom';
}

// IANA time zones for a select: the browser's list plus UTC and `extra` (an API value can be an
// alias the browser does not list).
export function timeZones(...extra) {
  let list = [];
  try {
    list = Intl.supportedValuesOf('timeZone');
  } catch {
    // older browsers: only the given zones
  }
  return [...new Set([...extra.filter(Boolean), 'UTC', ...list])].sort();
}

// API calls turning the schedule variables `before` into the form rows `after`
// ({key, value, variable_type}): rows without a key are ignored, a renamed key is a delete plus a
// create. Deletes come first.
export function scheduleVarOps(before, after) {
  const old = new Map(before.map((v) => [v.key, v]));
  const next = new Map(after.filter((v) => v.key.trim()).map((v) => [v.key.trim(), v]));
  const ops = [];
  old.forEach((v, key) => {
    if (!next.has(key)) ops.push({ method: 'del', key });
  });
  next.forEach((v, key) => {
    const o = old.get(key);
    const body = { value: v.value, variable_type: v.variable_type };
    if (!o) ops.push({ method: 'post', key, body: { key, ...body } });
    else if (o.value !== v.value || o.variable_type !== v.variable_type) ops.push({ method: 'put', key, body });
  });
  return ops;
}

// Stages of the pipeline graph from its jobs and trigger jobs (bridges, flagged `bridge`). Stage
// order follows creation order: jobs and bridges share ids and are created stage by stage.
export function pipelineStages(jobs, bridges = []) {
  const byStage = new Map();
  [...jobs, ...bridges.map((b) => ({ ...b, bridge: true }))]
    .sort((a, b) => a.id - b.id)
    .forEach((j) => {
      if (!byStage.has(j.stage)) byStage.set(j.stage, []);
      byStage.get(j.stage).push(j);
    });
  return [...byStage].map(([name, list]) => ({ name, jobs: list }));
}

// SPA path of a downstream pipeline (from its web_url) and its project path when it belongs to
// another project.
export function downstreamLink(dp, projectId) {
  const path = new URL(dp.web_url, 'http://localhost').pathname;
  const i = path.indexOf('/-/');
  return { to: path, project: dp.project_id !== projectId && i > 0 ? path.slice(1, i) : null };
}

// GitLab's success rate: passed tests among those that ran (skipped excluded), in percent.
export const successRate = (total, success, skipped) =>
  total - skipped > 0 ? Number(((success / (total - skipped)) * 100).toFixed(2)) : 0;

// Test durations (seconds, fractional): milliseconds under a second.
export function testTime(s) {
  if (!s) return '0ms';
  if (s < 1) return `${Math.round(s * 1000)}ms`;
  if (s < 60) return `${Number(s.toFixed(2))}s`;
  return `${Math.floor(s / 60)}m ${Math.floor(s % 60)}s`;
}

const CASE_ORDER = { failed: 0, error: 1, skipped: 2, success: 3 };
// Failed and errored cases first, report order otherwise (sort is stable).
export const sortCases = (cases) => [...cases].sort((a, b) => (CASE_ORDER[a.status] ?? 4) - (CASE_ORDER[b.status] ?? 4));

// "2 new failures, 1 fixed, 3 existing" for the MR test summary.
export function testSummaryText(r) {
  const n = (k) => (r[k] || []).length;
  const parts = [];
  if (n('new_failures')) parts.push(`${n('new_failures')} new failure${n('new_failures') === 1 ? '' : 's'}`);
  if (n('resolved_failures')) parts.push(`${n('resolved_failures')} fixed`);
  if (n('existing_failures')) parts.push(`${n('existing_failures')} existing`);
  return parts.length ? parts.join(', ') : 'no changed test results';
}

// Environments grouped as GitLab does: `review/a` and `review/b` go into folder "review", names
// without a slash stay top-level. Keeps the input order (the API sorts by name).
export function envFolders(envs) {
  const out = [];
  const folders = new Map();
  envs.forEach((env) => {
    const i = env.name.indexOf('/');
    if (i < 0) {
      out.push({ env });
      return;
    }
    const folder = env.name.slice(0, i);
    if (!folders.has(folder)) {
      folders.set(folder, { folder, envs: [] });
      out.push(folders.get(folder));
    }
    folders.get(folder).envs.push(env);
  });
  return out;
}

// Breadcrumb of a slash-separated path: [{name, path}] from the top folder down.
export function pathCrumbs(path) {
  const parts = String(path || '').split('/').filter(Boolean);
  return parts.map((name, i) => ({ name, path: parts.slice(0, i + 1).join('/') }));
}

// The URL when it is http(s), else null: environment URLs can come from .gitlab-ci.yml.
export const safeHttpUrl = (url) => (typeof url === 'string' && /^https?:\/\//i.test(url) ? url : null);
