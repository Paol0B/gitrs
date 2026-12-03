module.exports = {
  presets: [require('@gitlab/ui/tailwind.defaults')],
  content: [
    './index.html',
    './src/**/*.{vue,js}',
    './node_modules/@gitlab/ui/dist/components/**/*.js',
    // Class names some components pick at runtime (GlIcon's gl-fill-icon-*, ...) live here.
    './node_modules/@gitlab/ui/dist/utils/**/*.js',
  ],
};
