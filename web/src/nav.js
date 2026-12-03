// Sidebar navigation per context. Items: {id, text, icon?, to, match?: path prefixes after the
// context base ('$' suffix = exact)}. Only features gitrs has are listed.
import { session } from './session';
import { accessLevel, ACCESS, avatarSrc, encSegments, projectUrl } from './utils';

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
        { id: 'milestones', text: 'Milestones', to: u('/-/milestones'), match: ['/-/milestones'] },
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
      ],
    },
    {
      id: 'build', text: 'Build', icon: 'rocket', items: [
        { id: 'pipelines', text: 'Pipelines', to: u('/-/pipelines'), match: ['/-/pipelines'] },
        { id: 'jobs', text: 'Jobs', to: u('/-/jobs'), match: ['/-/jobs'] },
      ],
    },
    {
      id: 'deploy', text: 'Deploy', icon: 'deployments', items: [
        { id: 'releases', text: 'Releases', to: u('/-/releases'), match: ['/-/releases'] },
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

// The sidebar context for a route (null: no sidebar, e.g. sign-in pages).
export function navContext(route, project) {
  const path = route.path;
  if (route.matched.some((r) => r.meta.bare)) return null;
  if (route.matched.some((r) => r.meta.project)) return project ? projectContext(project) : { type: 'project', label: 'Project', loading: true };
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
      { id: 'preferences', text: 'Preferences', icon: 'preferences', to: '/-/user_settings/preferences' },
      { id: 'tokens', text: 'Access tokens', icon: 'token', to: '/-/user_settings/personal_access_tokens' },
      ...(session.mcpEnabled ? [{ id: 'mcp', text: 'MCP', icon: 'connected', to: '/-/user_settings/mcp' }] : []),
      { id: 'security', text: 'Password and authentication', icon: 'lock', to: '/-/user_settings/security' },
    ]);
  }
  if (session.user) {
    return flat('work', 'Your work', '/dashboard/projects', [
      { id: 'projects', text: 'Projects', icon: 'project', to: '/dashboard/projects' },
      { id: 'todos', text: 'To-Do List', icon: 'todo-done', to: '/dashboard/todos', counter: 'todos' },
      { id: 'explore', text: 'Explore projects', icon: 'compass', to: '/explore/projects' },
    ]);
  }
  return flat('explore', 'Explore', '/explore/projects', [
    { id: 'explore', text: 'Projects', icon: 'project', to: '/explore/projects' },
  ]);
}
