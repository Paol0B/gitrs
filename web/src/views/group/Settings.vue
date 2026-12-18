<template>
  <div class="gl-max-w-limited">
    <h1 class="gl-mb-5 gl-mt-0 gl-text-size-h1">General settings</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="saved" variant="success" class="gl-mb-4" @dismiss="saved = false">Settings saved.</gl-alert>

    <settings-block title="Naming and visibility" description="Name, avatar, description and visibility of the group." expanded>
      <gl-form-group label="Group avatar" description="Shown in group lists, the sidebar and the breadcrumb. Maximum 200 KB.">
        <avatar-picker
          :src="group.avatar_url"
          :entity-name="group.name"
          :entity-id="group.id"
          shape="rect"
          :upload-path="`/-/groups/${group.id}/avatar`"
          :remove-path="`/-/groups/${group.id}/avatar`"
          @changed="$emit('group-updated', { avatar_url: $event })"
        />
      </gl-form-group>
      <gl-form @submit.prevent="save">
        <gl-form-group label="Group name" label-for="g-name">
          <gl-form-input id="g-name" v-model="form.name" required />
        </gl-form-group>
        <gl-form-group label="Group description (optional)" label-for="g-desc">
          <gl-form-textarea id="g-desc" v-model="form.description" rows="3" />
        </gl-form-group>
        <gl-form-group label="Visibility" description="Not more visible than the parent group, and not less visible than any subgroup or project.">
          <gl-form-radio-group v-model="form.visibility" :options="visibilities" />
        </gl-form-group>
        <gl-button type="submit" variant="confirm" :loading="saving">Save changes</gl-button>
      </gl-form>
    </settings-block>

    <settings-block title="Advanced" description="Change the URL of the group, or delete it." danger>
      <div class="settings-row">
        <h3>Change group URL</h3>
        <p class="gl-text-subtle">Changing the path changes the URL of the group, of its subgroups and of all their projects. Clones must update their remote URL.</p>
        <gl-form class="gl-flex gl-flex-wrap gl-items-end gl-gap-3" @submit.prevent="rename">
          <gl-form-group label="Path" label-for="g-path" class="gl-mb-0">
            <gl-form-input-group id="g-path" v-model="path">
              <template #prepend>
                <gl-input-group-text>{{ session.externalUrl }}/{{ parentPath }}</gl-input-group-text>
              </template>
            </gl-form-input-group>
          </gl-form-group>
          <gl-button type="submit" variant="danger" :loading="renaming" :disabled="!path.trim() || path === group.path">Change group URL</gl-button>
        </gl-form>
      </div>
      <div class="settings-row">
        <h3>Delete group</h3>
        <p>Only an empty group can be deleted: delete or transfer its subgroups and projects first. This cannot be undone.</p>
        <gl-button variant="danger" :loading="deleting" @click="remove">Delete group</gl-button>
      </div>
    </settings-block>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText } from '@gitlab/ui';
import { api } from '../../api';
import AvatarPicker from '../../components/AvatarPicker.vue';
import SettingsBlock from '../../components/SettingsBlock.vue';
import { confirmAction } from '../../confirm';
import { session } from '../../session';
import { groupApi } from '../../utils';

// Group > Settings > General (Owner): avatar, name, description, visibility, path, delete.
export default {
  name: 'GroupSettings',
  components: { AvatarPicker, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText, SettingsBlock },
  props: { group: { type: Object, required: true } },
  data() {
    return {
      session,
      form: { name: this.group.name, description: this.group.description || '', visibility: this.group.visibility },
      path: this.group.path, saving: false, saved: false, renaming: false, deleting: false, error: '',
      visibilities: [
        { value: 'private', text: 'Private: only members can see the group and its projects' },
        { value: 'internal', text: 'Internal: any signed-in user can see the group' },
        { value: 'public', text: 'Public: anyone can see the group, without signing in' },
      ],
    };
  },
  computed: {
    parentPath() {
      const segs = this.group.full_path.split('/');
      return segs.length > 1 ? `${segs.slice(0, -1).join('/')}/` : '';
    },
  },
  methods: {
    async put(body) {
      this.error = '';
      this.saved = false;
      try {
        this.$emit('group-updated', await api.put(groupApi(this.group), body));
        this.saved = true;
      } catch (e) {
        this.error = e.message;
      }
    },
    async save() {
      this.saving = true;
      await this.put(this.form);
      this.saving = false;
    },
    async rename() {
      this.renaming = true;
      await this.put({ path: this.path.trim() });
      this.renaming = false;
    },
    async remove() {
      const body = `Delete the group ${this.group.full_path}? This cannot be undone.`;
      if (!(await confirmAction({ title: 'Delete group', body, ok: 'Delete group' }))) return;
      this.deleting = true;
      this.error = '';
      try {
        await api.del(groupApi(this.group));
        const parent = this.parentPath.replace(/\/$/, '');
        this.$router.push(parent ? `/groups/${parent}` : '/dashboard/groups').catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.deleting = false;
      }
    },
  },
};
</script>
