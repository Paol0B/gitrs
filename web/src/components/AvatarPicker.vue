<template>
  <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-5">
    <gl-avatar :size="96" :src="avatarSrc(src)" :entity-name="entityName" :entity-id="entityId" :shape="shape" />
    <div class="gl-flex gl-flex-col gl-gap-2">
      <div class="gl-flex gl-flex-wrap gl-gap-2">
        <gl-button icon="upload" @click="$refs.file.click()">Choose file…</gl-button>
        <gl-button v-if="src" variant="danger" category="secondary" :loading="removing" @click="remove">Remove avatar</gl-button>
      </div>
      <span class="meta">PNG, JPEG, GIF, WebP or BMP. It is cropped to a square and saved at {{ OUT }}×{{ OUT }}.</span>
      <p v-if="error" class="gl-m-0 gl-text-danger">{{ error }}</p>
      <input ref="file" type="file" class="gl-hidden" accept="image/png,image/jpeg,image/gif,image/webp,image/bmp,image/x-icon" @change="pick" />
    </div>

    <gl-modal
      v-model="cropping"
      modal-id="avatar-crop"
      title="Crop avatar"
      size="sm"
      :action-primary="{ text: 'Set new avatar', attributes: { variant: 'confirm', loading: uploading } }"
      :action-cancel="{ text: 'Cancel' }"
      @primary.prevent="upload"
    >
      <div
        class="crop-box"
        :class="{ round: shape === 'circle' }"
        :style="{ width: `${BOX}px`, height: `${BOX}px` }"
        @pointerdown="dragStart"
        @pointermove="dragMove"
        @pointerup="dragEnd"
        @pointercancel="dragEnd"
        @wheel.prevent="wheel"
      >
        <img v-if="image" :src="image.src" alt="" draggable="false" :style="imageStyle" />
      </div>
      <label class="gl-mt-4 gl-flex gl-items-center gl-gap-3">
        <span class="gl-text-subtle">Zoom</span>
        <input v-model.number="zoom" type="range" min="1" max="5" step="0.01" class="gl-grow" aria-label="Zoom" />
      </label>
      <p class="meta gl-mb-0">Drag the image to choose the visible part.</p>
      <p v-if="error" class="gl-mb-0 gl-mt-3 gl-text-danger">{{ error }}</p>
    </gl-modal>
  </div>
</template>

<script>
import { GlAvatar, GlButton, GlModal } from '@gitlab/ui';
import { request } from '../api';
import { avatarSrc } from '../utils';

const BOX = 256; // crop viewport, px
const OUT = 192; // saved size, px
const MAX_BYTES = 200 * 1024;

const toBlob = (canvas, type, quality) => new Promise((resolve) => canvas.toBlob(resolve, type, quality));

// Avatar with upload (square crop, 192x192, PNG or WebP under 200 KB) and remove.
// `uploadPath`: PUT multipart field "avatar"; `removePath`: DELETE. Emits "changed" with the new URL or null.
export default {
  name: 'AvatarPicker',
  components: { GlAvatar, GlButton, GlModal },
  props: {
    src: { type: String, default: null },
    entityName: { type: String, required: true },
    entityId: { type: Number, default: 0 },
    shape: { type: String, default: 'circle' },
    uploadPath: { type: String, required: true },
    removePath: { type: String, required: true },
  },
  data: () => ({ BOX, OUT, cropping: false, image: null, zoom: 1, x: 0, y: 0, drag: null, uploading: false, removing: false, error: '' }),
  computed: {
    // Scale that makes the image cover the crop box at zoom 1.
    baseScale() {
      return this.image ? BOX / Math.min(this.image.naturalWidth, this.image.naturalHeight) : 1;
    },
    scale() {
      return this.baseScale * this.zoom;
    },
    imageStyle() {
      return { width: `${this.image.naturalWidth * this.scale}px`, transform: `translate(${this.x}px, ${this.y}px)` };
    },
  },
  watch: {
    zoom(z, old) {
      // Zoom around the center of the box.
      const k = z / old;
      const c = BOX / 2;
      this.x = c - (c - this.x) * k;
      this.y = c - (c - this.y) * k;
      this.clamp();
    },
  },
  methods: {
    avatarSrc,
    pick(e) {
      const file = e.target.files[0];
      e.target.value = '';
      if (!file) return;
      this.error = '';
      // A data: URL (allowed by the CSP, blob: is not) feeds both the preview and the canvas.
      const reader = new FileReader();
      reader.onload = () => {
        const img = new Image();
        img.onload = () => {
          this.image = img;
          this.zoom = 1;
          // After the zoom watcher has run for the reset.
          this.$nextTick(() => {
            const s = this.baseScale;
            this.x = (BOX - img.naturalWidth * s) / 2;
            this.y = (BOX - img.naturalHeight * s) / 2;
            this.cropping = true;
          });
        };
        img.onerror = () => {
          this.error = 'This file is not an image the browser can read.';
        };
        img.src = reader.result;
      };
      reader.readAsDataURL(file);
    },
    clamp() {
      const w = this.image.naturalWidth * this.scale;
      const h = this.image.naturalHeight * this.scale;
      this.x = Math.min(0, Math.max(BOX - w, this.x));
      this.y = Math.min(0, Math.max(BOX - h, this.y));
    },
    dragStart(e) {
      this.drag = { px: e.clientX, py: e.clientY, x: this.x, y: this.y };
      e.currentTarget.setPointerCapture(e.pointerId);
    },
    dragMove(e) {
      if (!this.drag) return;
      this.x = this.drag.x + e.clientX - this.drag.px;
      this.y = this.drag.y + e.clientY - this.drag.py;
      this.clamp();
    },
    dragEnd() {
      this.drag = null;
    },
    wheel(e) {
      this.zoom = Math.min(5, Math.max(1, this.zoom - e.deltaY * 0.002));
    },
    // The visible square, resized to OUT x OUT; the smaller of PNG and WebP under the size limit.
    async encode() {
      const canvas = document.createElement('canvas');
      canvas.width = OUT;
      canvas.height = OUT;
      const ctx = canvas.getContext('2d');
      ctx.imageSmoothingQuality = 'high';
      const side = BOX / this.scale;
      ctx.drawImage(this.image, -this.x / this.scale, -this.y / this.scale, side, side, 0, 0, OUT, OUT);
      const candidates = [await toBlob(canvas, 'image/png'), await toBlob(canvas, 'image/webp', 0.9)].filter((b) => b && b.size);
      for (let q = 0.8; q >= 0.4; q -= 0.2) {
        if (candidates.some((b) => b.size <= MAX_BYTES)) break;
        candidates.push(await toBlob(canvas, 'image/webp', q));
      }
      const blob = candidates.filter((b) => b && b.size <= MAX_BYTES).sort((a, b) => a.size - b.size)[0];
      if (!blob) throw new Error('The image is too large even after compression.');
      return blob;
    },
    async upload() {
      this.uploading = true;
      this.error = '';
      try {
        const blob = await this.encode();
        const form = new FormData();
        form.append('avatar', blob, blob.type === 'image/webp' ? 'avatar.webp' : 'avatar.png');
        const res = await request('PUT', this.uploadPath, { body: form });
        this.cropping = false;
        this.$emit('changed', (res && res.avatar_url) || null);
      } catch (e) {
        this.error = e.status === 413 ? 'The image is larger than 200 KB.' : e.message;
      } finally {
        this.uploading = false;
      }
    },
    async remove() {
      this.removing = true;
      this.error = '';
      try {
        await request('DELETE', this.removePath);
        this.$emit('changed', null);
      } catch (e) {
        this.error = e.message;
      } finally {
        this.removing = false;
      }
    },
  },
};
</script>
