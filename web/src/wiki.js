// Wiki helpers (E6.2); no imports, so `npm test` loads them in Node.

// The backend's rules: slug = title with spaces as "-" ("/" makes a sub-page), title = last segment
// with "-" as spaces.
export const wikiSlug = (title) => title.trim().replace(/^\/+|\/+$/g, '').replace(/ /g, '-');
export const wikiTitle = (slug) => slug.split('/').pop().replace(/-/g, ' ');

// API, SPA and raw-file paths of a project's wiki. API slugs are one URL segment ("/" as %2F).
export const wikiApi = (project, slug) => `/projects/${project.id}/wikis${slug ? `/${encodeURIComponent(slug)}` : ''}`;
export const wikiUrl = (project, slug, suffix = '') => `/${project.path_with_namespace}/-/wikis/${slug.split('/').map(encodeURIComponent).join('/')}${suffix}`;
export const wikiRaw = (project) => `/-/projects/${project.id}/wikis/-/raw/`;

// Attachments are linked relative to the wiki root (`uploads/<hash>/<name>`): point them at the raw
// endpoint, whatever the depth of the page. `html` is the server's rendered markdown.
export const wikiUploads = (html, base) => html.replace(/(\s(?:src|href)=")(?:\.\/)?uploads\//g, `$1${base}uploads/`);

// Pages as a tree, flattened in display order: [{depth, title, slug (null for a folder that is not
// a page), dir}], siblings sorted by name, case-insensitively.
export function wikiTree(slugs) {
  const root = { children: new Map() };
  for (const slug of slugs) {
    let node = root;
    for (const name of slug.split('/')) {
      if (!node.children.has(name)) node.children.set(name, { name, slug: null, children: new Map() });
      node = node.children.get(name);
    }
    node.slug = slug;
  }
  const rows = [];
  const walk = (node, depth) => {
    [...node.children.values()]
      .sort((a, b) => a.name.localeCompare(b.name, 'en', { sensitivity: 'base' }))
      .forEach((c) => {
        rows.push({ depth, title: c.name.replace(/-/g, ' '), slug: c.slug, dir: c.children.size > 0 });
        walk(c, depth + 1);
      });
  };
  walk(root, 0);
  return rows;
}
