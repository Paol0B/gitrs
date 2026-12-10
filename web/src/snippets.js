// Snippet helpers (E6.3); no imports, so `npm test` loads them in Node.

export const MAX_SNIPPET_FILES = 10;

// API and SPA paths of a personal snippet (project = null) or a project's.
export const snippetApi = (project, id, suffix = '') => `${project ? `/projects/${project.id}` : ''}/snippets${id ? `/${id}` : ''}${suffix}`;
export const snippetUrl = (project, id, suffix = '') => `${project ? `/${project.path_with_namespace}` : ''}/-/snippets${id ? `/${id}` : ''}${suffix}`;
export const snippetFileApi = (project, id, path) => snippetApi(project, id, `/files/main/${encodeURIComponent(path)}/raw`);

// `files` actions of PUT /snippets/:id from the files as loaded ({path, content}) and as edited
// ({path, content, original: the loaded path, or null for a new file}). The server applies them in
// order and refuses to create a name that still exists: deletes first, then moves, updates, creates.
// shortcut: swapping two file names in one save is not supported (the server refuses the first move).
export function snippetFileActions(before, after) {
  const old = new Map(before.map((f) => [f.path, f.content]));
  const kept = new Set(after.map((f) => f.original).filter(Boolean));
  const out = before.filter((f) => !kept.has(f.path)).map((f) => ({ action: 'delete', file_path: f.path }));
  const moves = [];
  const updates = [];
  const creates = [];
  for (const f of after) {
    if (!f.original) creates.push({ action: 'create', file_path: f.path, content: f.content });
    else if (f.path !== f.original) {
      moves.push({ action: 'move', previous_path: f.original, file_path: f.path, ...(f.content === old.get(f.original) ? {} : { content: f.content }) });
    } else if (f.content !== old.get(f.path)) updates.push({ action: 'update', file_path: f.path, content: f.content });
  }
  return [...out, ...moves, ...updates, ...creates];
}
