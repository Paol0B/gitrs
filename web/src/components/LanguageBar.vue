<template>
  <div v-if="langs.length" class="lang">
    <button type="button" class="lang-bar" :aria-expanded="String(open)" aria-label="Repository languages, show details" @click="open = !open">
      <span
        v-for="l in langs"
        :key="l.name"
        class="lang-seg"
        :style="{ width: `${l.pct}%`, background: l.color }"
        :title="`${l.name} ${l.pct}%`"
      ></span>
    </button>
    <ul v-if="open" class="lang-legend">
      <li v-for="l in langs" :key="l.name">
        <span class="label-dot" :style="{ background: l.color }"></span>
        <span class="gl-font-bold">{{ l.name }}</span>
        <span class="gl-text-subtle">{{ l.pct }}%</span>
      </li>
    </ul>
  </div>
</template>

<script>
// Colors from GitHub Linguist (what GitLab uses); unknown languages get a neutral gray.
const COLORS = {
  Rust: '#dea584', Vue: '#41b883', JavaScript: '#f1e05a', TypeScript: '#3178c6', TSX: '#3178c6', Python: '#3572A5',
  Go: '#00ADD8', C: '#555555', 'C++': '#f34b7d', 'C#': '#178600', Java: '#b07219', Kotlin: '#A97BFF', Swift: '#F05138',
  Ruby: '#701516', PHP: '#4F5D95', Shell: '#89e051', PowerShell: '#012456', Batchfile: '#C1F12E', HTML: '#e34c26',
  CSS: '#563d7c', SCSS: '#c6538c', Sass: '#a53b70', Less: '#1d365d', Lua: '#000080', Perl: '#0298c3', Haskell: '#5e5086',
  Scala: '#c22d40', Dart: '#00B4AB', Elixir: '#6e4a7e', Erlang: '#B83998', Clojure: '#db5855', Zig: '#ec915c',
  Nim: '#ffc200', OCaml: '#ef7a08', 'F#': '#b845fc', 'Visual Basic .NET': '#945db7', 'Objective-C': '#438eff',
  'Objective-C++': '#6866fb', R: '#198CE7', Julia: '#a270ba', Groovy: '#4298b8', Svelte: '#ff3e00', Astro: '#ff5a03',
  Makefile: '#427819', CMake: '#DA3434', Nix: '#7e7eff', QML: '#44a51c', Assembly: '#6E4C13', 'Vim Script': '#199f4b',
  'Emacs Lisp': '#c065db', Fortran: '#4d41b1', Pascal: '#E3F171', Solidity: '#AA6746', HCL: '#844FBA', GLSL: '#5686a5',
  TeX: '#3D6117', 'Jupyter Notebook': '#DA5B0B', Elm: '#60B5CC', Crystal: '#000100', Verilog: '#b2b7f8', VHDL: '#adb2cb',
  Cuda: '#3A4E3A', Dockerfile: '#384d54',
};
const NEUTRAL = '#8a8888';

// Thin multi-colored bar of GET /projects/:id/languages ({name: percent}); click shows the legend.
export default {
  name: 'LanguageBar',
  props: { languages: { type: Object, default: () => ({}) } },
  data: () => ({ open: false }),
  computed: {
    langs() {
      return Object.entries(this.languages || {})
        .filter(([, pct]) => pct > 0)
        .sort((a, b) => b[1] - a[1])
        .map(([name, pct]) => ({ name, pct: Math.round(pct * 100) / 100, color: COLORS[name] || NEUTRAL }));
    },
  },
};
</script>
