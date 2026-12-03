<template>
  <!-- gitrs mark: a white arctic fox with heterochromatic eyes (same drawing as public/favicon.svg). -->
  <svg :width="size" :height="size" viewBox="0 0 32 32" aria-hidden="true" focusable="false">
    <path
      fill="#98aabe"
      stroke="#98aabe"
      stroke-width="1.1"
      stroke-linejoin="round"
      d="M5 3.5 12.6 9.6h6.8L27 3.5l-.4 9.3 2.9 3.4-1.8.6 1.5 2-4.2 1.4L16 29.3l-8-9.1-4.2-1.4 1.5-2-1.8-.6 2.9-3.4z"
    />
    <path fill="#f3f6fa" d="M5.4 12.8 12.6 9.6h6.8l7.2 3.2 2.9 3.4-1.8.6 1.5 2-4.2 1.4L16 29.3l-8-9.1-4.2-1.4 1.5-2-1.8-.6z" />
    <path fill="#fff" d="M12.6 9.6h6.8L16 19.4z" />
    <path fill="#d6e0ea" d="M3.8 18.8 8 20.2l8 9.1-3.2-8.6zM28.2 18.8 24 20.2l-8 9.1 3.2-8.6z" />
    <path fill="#e6ecf3" d="M5 3.5 12.6 9.6 5.4 12.8zM27 3.5 19.4 9.6l7.2 3.2z" />
    <path fill="#7a8ca1" d="M6.6 6.5 10.9 9.9l-4 1.8zM25.4 6.5 21.1 9.9l4 1.8z" />
    <path fill="#1b2330" d="m8.6 16.4 3.2-1.6 3 1.7-3.1 1.6zM23.4 16.4l-3.2-1.6-3 1.7 3.1 1.6z" />
    <path fill="#f29b2e" d="m9.7 16.4 2.1-1 1.8 1.1-2 1z" />
    <path fill="#5cc8f5" d="m22.3 16.4-2.1-1-1.8 1.1 2 1z" />
    <path fill="#15181e" d="M14.4 26.4h3.2L16 28.9z" />
  </svg>
</template>

<script>
export default { name: 'AppLogo', props: { size: { type: Number, default: 24 } } };
</script>
