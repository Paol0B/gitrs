// Sidebar navigation per context. Items: {id, text, icon?, to, match?: path prefixes after the
// context base ('$' suffix = exact)}. Only features gitrs has are listed.
import { groupUrl } from './paths';
import { session } from './session';
import { accessLevel, ACCESS, avatarSrc, encSegments, groupLevel, projectUrl } from './utils';

// GitLab's default pins for projects.
export const DEFAULT_PINS = ['issues', 'merge_requests', 'pipelines', 'branches', 'members'];

function projectContext(p) {
  const u = (s) => projectUrl(p, s);
  const ref = p.default_branch ? encSegments(p.default_branch) : '';
  const code = !p.empty_repo && p.default_branch;
  const issues = p.issues_enabled !== false;
  const groups = [
    {
      id: 'manage', text: 'Manage', icon: 'users', items: [
        { id: 'members', text: 'Members', to: u('/-/project_members'), match: ['/-/project_members'] },
        { id: 'labels', text: 'Labels', to: u('/-/labels') },
      ],
    },
    {
      id: 'plan', text: 'Plan', icon: 'planning', items: [
        issues && { id: 'issues', text: 'Issues', to: u('/-/issues'), match: ['/-/issues'] },
        issues && { id: 'boards', text: 'Issue boards', to: u('/-/boards'), match: ['/-/boards'] },
        { id: 'milestones', text: 'Milestones', to: u('/-/milestones'), match: ['/-/milestones'] },
        { id: 'wiki', text: 'Wiki', to: u('/-/wikis/home'), match: ['/-/wikis'] },
      ],
    },
    {
      id: 'code', text: 'Code', icon: 'code', items: [
        p.merge_requests_enabled !== false && { id: 'merge_requests', text: 'Merge requests', to: u('/-/merge_requests'), match: ['/-/merge_requests'] },
        { id: 'repository', text: 'Repository', to: code ? u(`/-/tree/${ref}`) : u(''), match: ['/-/tree', '/-/blob', '/-/blame'] },
        { id: 'branches', text: 'Branches', to: u('/-/branches') },
        code && { id: 'commits', text: 'Commits', to: u(`/-/commits/${ref}`), match: ['/-/commits', '/-/commit/'] },
        { id: 'tags', text: 'Tags', to: u('/-/tags') },
        code && { id: 'compare', text: 'Compare revisions', to: u('/-/compare'), match: ['/-/compare'] },
        code && { id: 'graph', text: 'Repository graph', to: u(`/-/network/${ref}`), match: ['/-/network'] },
        code && { id: 'contributors', text: 'Contributors', to: u(`/-/graphs/${ref}`), match: ['/-/graphs'] },
        { id: 'snippets', text: 'Snippets', to: u('/-/snippets'), match: ['/-/snippets'] },
      ],
    },
    {
      id: 'build', text: 'Build', icon: 'rocket', items: [
        { id: 'pipelines', text: 'Pipelines', to: u('/-/pipelines'), match: ['/-/pipelines'] },
        { id: 'jobs', text: 'Jobs', to: u('/-/jobs'), match: ['/-/jobs'] },
        accessLevel(p) >= ACCESS.DEVELOPER && { id: 'pipeline_schedules', text: 'Pipeline schedules', to: u('/-/pipeline_schedules'), match: ['/-/pipeline_schedules'] },
      ],
    },
    {
      id: 'deploy', text: 'Deploy', icon: 'deployments', items: [
        { id: 'releases', text: 'Releases', to: u('/-/releases'), match: ['/-/releases'] },
        { id: 'environments', text: 'Environments', to: u('/-/environments'), match: ['/-/environments'] },
        p.packages_enabled !== false && { id: 'packages', text: 'Package registry', to: u('/-/packages'), match: ['/-/packages'] },
        p.container_registry_enabled !== false && { id: 'container_registry', text: 'Container registry', to: u('/-/container_registry'), match: ['/-/container_registry'] },
      ],
    },
    accessLevel(p) >= ACCESS.MAINTAINER && {
      id: 'settings', text: 'Settings', icon: 'settings', items: [
        { id: 'settings_general', text: 'General', pinText: 'General settings', to: u('/-/settings/general'), match: ['/-/settings/general', '/-/settings$'] },
        { id: 'settings_repository', text: 'Repository', pinText: 'Repository settings', to: u('/-/settings/repository') },
        { id: 'settings_ci_cd', text: 'CI/CD', pinText: 'CI/CD settings', to: u('/-/settings/ci_cd') },
        { id: 'hooks', text: 'Webhooks', to: u('/-/hooks') },
      ],
    },
  ];
  return {
    type: 'project',
    label: 'Project',
    base: u(''),
    header: { text: p.name, to: u(''), entityId: p.id, src: avatarSrc(p.avatar_url) },
    groups: groups.filter(Boolean).map((g) => ({ ...g, items: g.items.filter(Boolean) })).filter((g) => g.items.length),
    pins: true,
  };
}

const flat = (type, label, base, items) => ({ type, label, base: '', home: base, items, pins: false });

// GitLab's group sidebar, flat (no pins: its ids would mix with the project pins).
function groupContext(g) {
  const u = (s) => groupUrl(g, s);
  const level = groupLevel(g);
  const items = [
    { id: 'overview', text: 'Subgroups and projects', icon: 'group', to: u('') },
    { id: 'issues', text: 'Issues', icon: 'issues', to: u('/-/issues') },
    { id: 'merge_requests', text: 'Merge requests', icon: 'merge-request', to: u('/-/merge_requests') },
    { id: 'milestones', text: 'Milestones', icon: 'milestone', to: u('/-/milestones'), match: ['/-/milestones'] },
    { id: 'labels', text: 'Labels', icon: 'labels', to: u('/-/labels') },
    { id: 'members', text: 'Members', icon: 'users', to: u('/-/group_members') },
    level >= ACCESS.OWNER && { id: 'settings', text: 'General settings', icon: 'settings', to: u('/-/settings/general') },
    level >= ACCESS.MAINTAINER && { id: 'ci_cd', text: 'CI/CD settings', icon: 'rocket', to: u('/-/settings/ci_cd') },
  ];
  return { ...flat('group', 'Group', u(''), items.filter(Boolean)), base: u(''), header: { text: g.name, to: u(''), entityId: g.id, src: avatarSrc(g.avatar_url) } };
}

// The sidebar context for a route (null: no sidebar, e.g. sign-in pages).
export function navContext(route, project, group) {
  const path = route.path;
  if (route.matched.some((r) => r.meta.bare)) return null;
  if (route.matched.some((r) => r.meta.project)) return project ? projectContext(project) : { type: 'project', label: 'Project', loading: true };
  if (route.matched.some((r) => r.meta.group)) return group ? groupContext(group) : { type: 'group', label: 'Group', loading: true };
  if (path.startsWith('/admin')) {
    return flat('admin', 'Admin area', '/admin/users', [
      { id: 'users', text: 'Users', icon: 'users', to: '/admin/users' },
      { id: 'runners', text: 'Runners', icon: 'pipeline', to: '/admin/runners' },
      { id: 'settings', text: 'Settings', icon: 'settings', to: '/admin/settings' },
    ]);
  }
  if (path.startsWith('/-/user_settings')) {
    return flat('user', 'User settings', '/-/user_settings/profile', [
      { id: 'profile', text: 'Profile', icon: 'profile', to: '/-/user_settings/profile' },
      { id: 'emails', text: 'Emails', icon: 'mail', to: '/-/user_settings/emails' },
      { id: 'preferences', text: 'Preferences', icon: 'preferences', to: '/-/user_settings/preferences' },
      { id: 'tokens', text: 'Access tokens', icon: 'token', to: '/-/user_settings/personal_access_tokens' },
      ...(session.mcpEnabled ? [{ id: 'mcp', text: 'MCP', icon: 'connected', to: '/-/user_settings/mcp' }] : []),
      { id: 'security', text: 'Password and authentication', icon: 'lock', to: '/-/user_settings/security' },
      { id: 'ssh_keys', text: 'SSH keys', icon: 'key', to: '/-/user_settings/ssh_keys' },
      { id: 'gpg_keys', text: 'GPG keys', icon: 'key', to: '/-/user_settings/gpg_keys' },
    ]);
  }
  if (session.user) {
    const mine = (kind, key) => ({ path: `/dashboard/${kind}`, query: { [key]: session.user.username } });
    return flat('work', 'Your work', '/dashboard/projects', [
      { id: 'projects', text: 'Projects', icon: 'project', to: '/dashboard/projects' },
      { id: 'issues', text: 'Issues', icon: 'issues', to: mine('issues', 'assignee_username'), match: ['/dashboard/issues'], counter: 'issues' },
      { id: 'merge_requests', text: 'Merge requests', icon: 'merge-request', to: mine('merge_requests', 'assignee_username'), match: ['/dashboard/merge_requests'], counter: 'mrsAssigned' },
      { id: 'groups', text: 'Groups', icon: 'group', to: '/dashboard/groups' },
      { id: 'todos', text: 'To-Do List', icon: 'todo-done', to: '/dashboard/todos', counter: 'todos' },
      { id: 'snippets', text: 'Snippets', icon: 'snippet', to: '/-/snippets', match: ['/-/snippets'] },
      { id: 'explore', text: 'Explore projects', icon: 'compass', to: '/explore/projects' },
    ]);
  }
  return flat('explore', 'Explore', '/explore/projects', [
    { id: 'explore', text: 'Projects', icon: 'project', to: '/explore/projects' },
    { id: 'snippets', text: 'Snippets', icon: 'snippet', to: '/-/snippets', match: ['/-/snippets'] },
  ]);
}
