// Package and container registry helpers (E6.4, E6.5); no imports, so `npm test` loads them in Node.

export const PACKAGE_TYPES = [
  { value: 'generic', text: 'Generic' },
  { value: 'npm', text: 'npm' },
  { value: 'nuget', text: 'NuGet' },
  { value: 'cargo', text: 'Cargo' },
];
export const packageTypeName = (type) => (PACKAGE_TYPES.find((t) => t.value === type) || { text: type }).text;

// Download link of a package file, by type; same-origin, so the session cookie authenticates it.
export function packageFileUrl(projectId, pkg, fileName) {
  const base = `/api/v4/projects/${projectId}/packages`;
  const e = encodeURIComponent;
  switch (pkg.package_type) {
    case 'generic':
      return `${base}/generic/${e(pkg.name)}/${e(pkg.version)}/${e(fileName)}`;
    case 'npm':
      return `${base}/npm/${e(pkg.name)}/-/${e(fileName)}`;
    case 'nuget':
      return `${base}/nuget/download/${e(pkg.name.toLowerCase())}/${e(pkg.version.toLowerCase())}/${e(fileName)}`;
    case 'cargo':
      return `${base}/cargo/api/v1/crates/${e(pkg.name)}/${e(pkg.version)}/download`;
    default:
      return null;
  }
}

// How to install (and publish) a package of `type`: [{title, code}] with this instance's URLs.
// Without `pkg` (empty state) name and version are placeholders. `at`: {origin, projectId,
// rootNamespace, username, fileName}. Tokens stay placeholders: the page never knows one.
export function packageInstructions(type, at, pkg = null) {
  const api = `${at.origin}/api/v4/projects/${at.projectId}/packages`;
  const name = pkg ? pkg.name : '<name>';
  const version = pkg ? pkg.version : '<version>';
  const user = at.username || '<username>';
  if (type === 'generic') {
    const file = at.fileName || 'file.bin';
    const url = `"${api}/generic/${name}/${version}/${file}"`;
    return [
      { title: 'Upload a file', code: `curl --header "PRIVATE-TOKEN: <token>" --upload-file ${file} ${url}` },
      { title: 'Download it', code: `curl --header "PRIVATE-TOKEN: <token>" --output ${file} ${url}` },
    ];
  }
  if (type === 'npm') {
    const scope = pkg && pkg.name.startsWith('@') ? pkg.name.split('/')[0] : `@${at.rootNamespace}`;
    return [
      { title: '.npmrc in your project', code: `${scope}:registry=${api}/npm/\n//${new URL(at.origin).host}/api/v4/projects/${at.projectId}/packages/npm/:_authToken=<token>` },
      { title: 'Install', code: `npm install ${name}@${version}` },
      { title: 'Publish (from the package directory)', code: 'npm publish' },
    ];
  }
  if (type === 'nuget') {
    return [
      { title: 'Add the source', code: `dotnet nuget add source "${api}/nuget/index.json" --name gitrs --username ${user} --password <token>` },
      { title: 'Install', code: `dotnet add package ${name} --version ${version}` },
      { title: 'Publish', code: `dotnet nuget push ${name}.${version}.nupkg --source gitrs` },
    ];
  }
  if (type === 'cargo') {
    return [
      { title: '.cargo/config.toml', code: `[registries.gitrs]\nindex = "sparse+${api}/cargo/"\n\n[registry]\nglobal-credential-providers = ["cargo:token"]` },
      { title: 'Token (environment)', code: 'export CARGO_REGISTRIES_GITRS_TOKEN=<token>' },
      { title: 'Install', code: `cargo add ${name}@${version} --registry gitrs` },
      { title: 'Publish', code: 'cargo publish --registry gitrs' },
    ];
  }
  return [];
}

// docker commands for a project's image prefix (`<registry host[:port]>/<project path>`).
export function registryCommands(prefix) {
  const host = prefix.split('/')[0];
  return [
    { title: 'Sign in with your user name and a personal access token with the read_registry or write_registry scope', code: `docker login ${host}` },
    { title: 'Build and push an image (up to two more path levels: <prefix>/<name>)', code: `docker build -t ${prefix} .\ndocker push ${prefix}` },
    { title: 'In CI/CD jobs', code: 'docker login -u $CI_REGISTRY_USER -p $CI_REGISTRY_PASSWORD $CI_REGISTRY\ndocker build -t $CI_REGISTRY_IMAGE .\ndocker push $CI_REGISTRY_IMAGE' },
  ];
}
