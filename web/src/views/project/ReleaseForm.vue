<template>
  <div class="gl-max-w-limited">
    <h1 class="gl-mt-0 gl-text-size-h1">{{ editTag ? 'Edit release' : 'New release' }}</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-form v-else @submit.prevent="save">
      <gl-form-group label="Tag name" label-for="tag-name" :description="editTag ? '' : 'Choose an existing tag or type a new one.'">
        <gl-form-input id="tag-name" v-model="tagName" list="tag-options" :disabled="Boolean(editTag)" required autocomplete="off" />
        <datalist id="tag-options">
          <option v-for="t in tags" :key="t" :value="t"></option>
        </datalist>
      </gl-form-group>
      <gl-form-group v-if="newTag" label="Create from" description="The new tag is created from this branch or tag.">
        <ref-selector v-model="ref" :project="project" />
      </gl-form-group>
      <gl-form-group label="Release title" label-for="release-name">
        <gl-form-input id="release-name" v-model="name" :placeholder="tagName" />
      </gl-form-group>
      <gl-form-group label="Release notes">
        <markdown-editor v-model="description" :project="project" :rows="10" label="Release notes" placeholder="Write release notes…" />
      </gl-form-group>
      <gl-form-group label="Release assets" description="Links to files: upload a file or point to an external URL.">
        <div v-for="(l, i) in links" :key="i" class="gl-mb-2 gl-flex gl-flex-wrap gl-items-center gl-gap-2">
          <gl-form-input v-model="l.url" placeholder="https://…" class="gl-min-w-30 gl-grow" aria-label="URL" />
          <gl-form-input v-model="l.name" placeholder="Link title" class="gl-w-30" aria-label="Link title" />
          <gl-form-select v-model="l.link_type" :options="linkTypes" class="gl-w-15" aria-label="Type" />
          <gl-button icon="paperclip" :loading="l.uploading" aria-label="Upload file" title="Upload file" @click="pick(i)" />
          <gl-button icon="remove" category="tertiary" aria-label="Remove link" @click="links.splice(i, 1)" />
        </div>
        <input ref="file" type="file" class="gl-hidden" @change="upload" />
        <gl-button icon="plus" size="small" @click="addLink">Add another link</gl-button>
      </gl-form-group>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!tagName.trim()">{{ editTag ? 'Save changes' : 'Create release' }}</gl-button>
        <gl-button :to="url('/-/releases')">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import MarkdownEditor from '../../components/MarkdownEditor.vue';
import RefSelector from '../../components/RefSelector.vue';
import { invalidateRefs, refNames } from '../../refs';
import { session } from '../../session';
import { projectApi, projectUrl } from '../../utils';

const blankLink = () => ({ id: null, name: '', url: '', link_type: 'other', uploading: false });

export default {
  name: 'ProjectReleaseForm',
  components: { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormSelect, GlLoadingIcon, MarkdownEditor, RefSelector },
  props: { project: { type: Object, required: true } },
  data() {
    return {
      tagName: this.$route.query.tag_name || '', ref: this.project.default_branch || '', name: '', description: '',
      links: [], original: [], tags: [], loading: false, saving: false, error: '', uploadIndex: null,
      linkTypes: ['other', 'package', 'image', 'runbook'].map((v) => ({ value: v, text: v })),
    };
  },
  computed: {
    editTag() {
      return this.$route.params.tag || null;
    },
    newTag() {
      return !this.editTag && this.tagName.trim() && !this.tags.includes(this.tagName.trim());
    },
    base() {
      return projectApi(this.project, '/releases');
    },
  },
  async created() {
    this.loading = true;
    try {
      this.tags = (await refNames(this.project)).tags;
      if (this.editTag) {
        const r = await api.get(`${this.base}/${encodeURIComponent(this.editTag)}`);
        this.tagName = r.tag_name;
        this.name = r.name || '';
        this.description = r.description || '';
        this.original = (r.assets && r.assets.links) || [];
        this.links = this.original.map((l) => ({ id: l.id, name: l.name, url: l.url, link_type: l.link_type || 'other', uploading: false }));
      }
    } catch (e) {
      this.error = e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    url(s) {
      return projectUrl(this.project, s);
    },
    addLink() {
      this.links.push(blankLink());
    },
    pick(i) {
      this.uploadIndex = i;
      this.$refs.file.click();
    },
    // Uploads through project uploads and links the resulting file URL.
    async upload(e) {
      const file = e.target.files[0];
      e.target.value = '';
      const link = this.links[this.uploadIndex];
      if (!file || !link) return;
      link.uploading = true;
      try {
        const form = new FormData();
        form.append('file', file);
        const up = await api.post(projectApi(this.project, '/uploads'), form);
        link.url = up.full_path ? `${session.externalUrl}${up.full_path}` : `${session.externalUrl}/${this.project.path_with_namespace}${up.url}`;
        if (!link.name) link.name = file.name;
      } catch (err) {
        this.error = `Upload failed: ${err.message}`;
      } finally {
        link.uploading = false;
      }
    },
    async save() {
      this.saving = true;
      this.error = '';
      const tag = this.tagName.trim();
      const links = this.links.filter((l) => l.url.trim()).map((l) => ({ id: l.id, name: l.name.trim() || l.url.trim(), url: l.url.trim(), link_type: l.link_type }));
      try {
        if (!this.editTag) {
          const body = { tag_name: tag, name: this.name || tag, description: this.description, assets: { links: links.map(({ id, ...l }) => l) } };
          if (this.newTag) body.ref = this.ref;
          await api.post(this.base, body);
          invalidateRefs(this.project);
        } else {
          const base = `${this.base}/${encodeURIComponent(tag)}`;
          await api.put(base, { name: this.name || tag, description: this.description });
          const kept = new Set(links.filter((l) => l.id).map((l) => l.id));
          for (const old of this.original.filter((l) => !kept.has(l.id))) {
            await api.del(`${base}/assets/links/${old.id}`);
          }
          for (const l of links) {
            const old = this.original.find((o) => o.id === l.id);
            const body = { name: l.name, url: l.url, link_type: l.link_type };
            if (!l.id) await api.post(`${base}/assets/links`, body);
            else if (old.name !== l.name || old.url !== l.url || (old.link_type || 'other') !== l.link_type) await api.put(`${base}/assets/links/${l.id}`, body);
          }
        }
        this.$router.push(this.url('/-/releases')).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
