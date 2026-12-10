<template>
  <div class="page gl-max-w-limited">
    <h1 class="gl-mt-0 gl-text-size-h1">{{ parent ? 'Create subgroup' : 'Create group' }}</h1>
    <p v-if="parent" class="gl-text-subtle">In <router-link :to="groupUrl(parent)">{{ parent.full_name }}</router-link>.</p>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-form @submit.prevent="submit">
      <gl-form-group label="Group name" label-for="g-name">
        <gl-form-input id="g-name" v-model="name" required autofocus @input="syncPath" />
      </gl-form-group>
      <gl-form-group label="Group URL" label-for="g-path" description="Letters, digits, '_', '-' and '.'.">
        <gl-form-input-group id="g-path" v-model="path" @input="pathEdited = true">
          <template #prepend>
            <gl-input-group-text>{{ session.externalUrl }}/{{ parent ? `${parent.full_path}/` : '' }}</gl-input-group-text>
          </template>
        </gl-form-input-group>
      </gl-form-group>
      <gl-form-group label="Group description (optional)" label-for="g-desc">
        <gl-form-textarea id="g-desc" v-model="description" rows="3" />
      </gl-form-group>
      <gl-form-group label="Visibility level" :description="parent ? 'A subgroup cannot be more visible than its parent group.' : ''">
        <gl-form-radio-group v-model="visibility" :options="visibilities" />
      </gl-form-group>
      <div class="gl-flex gl-gap-2">
        <gl-button type="submit" variant="confirm" :loading="saving" :disabled="!name.trim() || !path.trim()">{{ parent ? 'Create subgroup' : 'Create group' }}</gl-button>
        <gl-button :to="parent ? groupUrl(parent) : '/dashboard/groups'">Cancel</gl-button>
      </div>
    </gl-form>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText } from '@gitlab/ui';
import { api } from '../../api';
import { groupUrl } from '../../paths';
import { session } from '../../session';
import { slugify, VISIBILITY_LEVELS } from '../../utils';

const TEXTS = {
  private: 'Private: only members can see the group and its projects',
  internal: 'Internal: any signed-in user can see the group',
  public: 'Public: anyone can see the group, without signing in',
};

// /groups/new, or /groups/new?parent_id=<id> for a subgroup.
export default {
  name: 'NewGroup',
  components: { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText },
  data: () => ({ session, parent: null, name: '', path: '', pathEdited: false, description: '', visibility: 'private', saving: false, error: '' }),
  computed: {
    // Not more visible than the parent.
    visibilities() {
      const max = this.parent ? VISIBILITY_LEVELS.indexOf(this.parent.visibility) : VISIBILITY_LEVELS.length - 1;
      return VISIBILITY_LEVELS.map((v, i) => ({ value: v, text: TEXTS[v], disabled: i > max }));
    },
  },
  async created() {
    document.title = 'New group · gitrs';
    const id = this.$route.query.parent_id;
    if (!id) return;
    try {
      this.parent = await api.get(`/groups/${encodeURIComponent(id)}`, { with_projects: false });
    } catch (e) {
      this.error = e.message;
    }
  },
  methods: {
    groupUrl,
    syncPath() {
      if (!this.pathEdited) this.path = slugify(this.name);
    },
    async submit() {
      this.saving = true;
      this.error = '';
      try {
        const g = await api.post('/groups', {
          name: this.name.trim(),
          path: this.path.trim(),
          description: this.description,
          visibility: this.visibility,
          ...(this.parent ? { parent_id: this.parent.id } : {}),
        });
        this.$router.push(groupUrl(g)).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
  },
};
</script>
