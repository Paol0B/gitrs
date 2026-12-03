<template>
  <!-- Miniature of the app in a theme: top bar, sidebar with an active item, content panel. -->
  <span class="theme-mini" :style="{ background: tokens.sidebar, borderColor: tokens.border }">
    <span class="theme-mini-top" :style="{ background: tokens.topbar }">
      <span class="theme-mini-line" :style="{ background: tokens.topbarText, width: '30%' }"></span>
    </span>
    <span class="theme-mini-body">
      <span class="theme-mini-side">
        <span class="theme-mini-item" :style="{ background: tokens.sidebarActive, boxShadow: `inset 2px 0 0 ${tokens.indicator}` }">
          <span class="theme-mini-line" :style="{ background: tokens.sidebarStrong }"></span>
        </span>
        <span class="theme-mini-item"><span class="theme-mini-line" :style="{ background: tokens.sidebarText }"></span></span>
        <span class="theme-mini-item"><span class="theme-mini-line" :style="{ background: tokens.sidebarText }"></span></span>
      </span>
      <span class="theme-mini-panel" :style="{ background: tokens.background, borderColor: tokens.border }">
        <span class="theme-mini-line" :style="{ background: tokens.heading, width: '55%' }"></span>
        <span class="theme-mini-line" :style="{ background: tokens.text, width: '85%' }"></span>
        <span class="theme-mini-line" :style="{ background: tokens.link, width: '40%' }"></span>
        <span class="theme-mini-dot" :style="{ background: tokens.accentFill }"></span>
      </span>
    </span>
  </span>
</template>

<script>
export default { name: 'ThemeMini', props: { tokens: { type: Object, required: true } } };
</script>
