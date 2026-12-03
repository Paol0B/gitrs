// Repository writes through POST /projects/:id/repository/commits (GitLab API v4).
import { api } from './api';
import { invalidateRefs, refNames } from './refs';
import { session } from './session';
import { compact, projectApi } from './utils';

// Upload cap: base64 inflates by 4/3 and the API body limit is 4 MiB.
export const MAX_UPLOAD = 3 * 1024 * 1024;

// Branch details (can_push, protected), or null when `ref` is not a branch.
export async function branchInfo(project, ref) {
  try {
    return await api.get(projectApi(project, `/repository/branches/${encodeURIComponent(ref)}`));
  } catch (e) {
    if (e.status === 404) return null;
    throw e;
  }
}

// GitLab's default name for a branch created from the web editor: <username>-<branch>-patch-<n>.
export async function patchBranchName(project, ref) {
  const { branches } = await refNames(project);
  const base = `${session.user.username}-${ref}-patch-`;
  let n = 1;
  while (branches.includes(`${base}${n}`)) n += 1;
  return `${base}${n}`;
}

// target: {branch, newBranch: bool, message}; actions as in the GitLab commits API.
export async function commitActions(project, refName, target, actions) {
  const body = compact({
    branch: target.branch,
    start_branch: target.newBranch ? refName : null,
    commit_message: target.message,
  });
  body.actions = actions;
  const commit = await api.post(projectApi(project, '/repository/commits'), body);
  if (target.newBranch) invalidateRefs(project);
  return commit;
}

// Where to go after a commit: the new merge request form, or `then` on the target branch.
export function afterCommit(project, refName, target, then) {
  if (target.newBranch && target.mr) {
    return {
      path: `/${project.path_with_namespace}/-/merge_requests/new`,
      query: { 'merge_request[source_branch]': target.branch, 'merge_request[target_branch]': refName },
    };
  }
  return then(target.branch);
}

// File bytes -> base64 (for uploads).
export function fileToBase64(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result).split(',')[1] || '');
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}
