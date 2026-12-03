import { api } from './api';
import { projectApi } from './utils';

const TTL = 60000;
const cache = new Map(); // project id -> { at, promise }

// Branch and tag names of a project, cached for a minute.
export function refNames(project) {
  const hit = cache.get(project.id);
  if (hit && Date.now() - hit.at < TTL) return hit.promise;
  const promise = Promise.all([
    api.all(projectApi(project, '/repository/branches')),
    api.all(projectApi(project, '/repository/tags')),
  ]).then(([branches, tags]) => ({
    branches: branches.map((b) => b.name),
    tags: tags.map((t) => t.name),
  }));
  promise.catch(() => cache.delete(project.id));
  cache.set(project.id, { at: Date.now(), promise });
  return promise;
}

export const invalidateRefs = (project) => cache.delete(project.id);

// Splits "<ref>/<path>" like GitLab: the longest prefix that names a branch or tag is the ref.
export async function splitRefPath(project, refpath) {
  if (!refpath) return { ref: project.default_branch, path: '' };
  const parts = refpath.split('/');
  if (parts.length > 1) {
    const { branches, tags } = await refNames(project);
    const names = new Set([...branches, ...tags]);
    for (let i = parts.length; i > 0; i -= 1) {
      const ref = parts.slice(0, i).join('/');
      if (names.has(ref)) return { ref, path: parts.slice(i).join('/') };
    }
  }
  return { ref: parts[0], path: parts.slice(1).join('/') };
}
