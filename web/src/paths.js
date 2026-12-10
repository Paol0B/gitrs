// Namespace paths (E6.1): a project is `<namespace full path>/<project path>`, the namespace a user
// (`alice`) or a group with subgroups (`acme/tools`). No imports, so `npm test` loads it in Node.

// One segment of a namespace or project path. Paths never start with "-", so a "/-/" segment always
// ends the path part of a URL. (vue-router escapes parentheses in patterns: character classes only.)
export const SEG = '[^/-][^/]*';
export const PROJECT_ROUTE = `/:namespace(${SEG})+/:project(${SEG})`;
export const GROUP_ROUTE = `/groups/:group(${SEG})+`;

export const groupUrl = (group, suffix = '') => `/groups/${group.full_path}${suffix}`;

// Breadcrumb items of a group path, one per level, each linking to its group page. `fullName` is
// GitLab's "Acme / Tools": its parts name the levels when they line up with the path.
export function groupCrumbs(fullPath, fullName = '') {
  const segs = fullPath.split('/');
  const names = fullName.split(' / ');
  return segs.map((s, i) => ({ text: names.length === segs.length ? names[i] : s, to: `/groups/${segs.slice(0, i + 1).join('/')}` }));
}

// Breadcrumb items of a project's namespace: the user page, or each group level.
export function namespaceCrumbs(project) {
  const ns = project.namespace || {};
  const path = ns.full_path || project.path_with_namespace.split('/').slice(0, -1).join('/');
  if (ns.kind !== 'group') return [{ text: path, to: `/${path}` }];
  return groupCrumbs(path, (project.name_with_namespace || '').split(' / ').slice(0, -1).join(' / '));
}
