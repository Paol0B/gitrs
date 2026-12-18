<template>
  <div class="gl-max-w-limited">
    <h1 class="gl-mb-5 gl-mt-0 gl-text-size-h1">General settings</h1>
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-alert v-if="saved" variant="success" class="gl-mb-4" @dismiss="saved = false">Settings saved.</gl-alert>

    <settings-block title="Naming and visibility" description="Name, avatar, description, visibility and default branch of the project." expanded>
      <gl-form-group label="Project avatar" description="Shown in project lists, the sidebar and the breadcrumb. Maximum 200 KB.">
        <avatar-picker
          :src="project.avatar_url"
          :entity-name="project.name"
          :entity-id="project.id"
          shape="rect"
          :upload-path="`/-/projects/${project.id}/avatar`"
          :remove-path="`/-/projects/${project.id}/avatar`"
          @changed="$emit('project-updated', { avatar_url: $event })"
        />
      </gl-form-group>
      <gl-form @submit.prevent="save">
        <gl-form-group label="Project name" label-for="p-name">
          <gl-form-input id="p-name" v-model="form.name" required />
        </gl-form-group>
        <gl-form-group label="Project description (optional)" label-for="p-desc">
          <gl-form-textarea id="p-desc" v-model="form.description" rows="3" />
        </gl-form-group>
        <gl-form-group label="Visibility" :description="isOwner ? '' : 'Only the owner can change the visibility.'">
          <gl-form-radio-group v-model="form.visibility" :options="visibilities" :disabled="!isOwner" />
        </gl-form-group>
        <gl-form-group label="Default branch">
          <ref-selector v-model="form.default_branch" :project="project" :tags="false" header-text="Default branch" />
        </gl-form-group>
        <gl-form-group label="Git Large File Storage (LFS)" description="Stores large files such as audio, video and graphics outside the Git repository.">
          <gl-form-checkbox v-model="form.lfs_enabled">Enable Git LFS</gl-form-checkbox>
        </gl-form-group>
        <gl-button type="submit" variant="confirm" :loading="saving">Save changes</gl-button>
      </gl-form>
    </settings-block>

    <settings-block title="Merge requests" description="How merge requests are merged, and what must hold before they can be.">
      <gl-form @submit.prevent="save">
        <gl-form-group label="Merge method">
          <gl-form-radio-group v-model="form.merge_method" :options="mergeMethods" />
        </gl-form-group>
        <gl-form-group label="Squash commits when merging">
          <gl-form-radio-group v-model="form.squash_option" :options="squashOptions" />
        </gl-form-group>
        <gl-form-group label="Merge checks">
          <gl-form-checkbox v-model="form.only_allow_merge_if_pipeline_succeeds">Pipelines must succeed</gl-form-checkbox>
          <gl-form-checkbox v-model="form.only_allow_merge_if_all_discussions_are_resolved">All threads must be resolved</gl-form-checkbox>
          <gl-form-checkbox v-model="form.remove_source_branch_after_merge">Enable "Delete source branch" option by default</gl-form-checkbox>
        </gl-form-group>
        <gl-button type="submit" variant="confirm" :loading="saving">Save changes</gl-button>
      </gl-form>
    </settings-block>

    <settings-block title="Merge request approvals" description="Who must approve a merge request before it can be merged.">
      <gl-form @submit.prevent="save">
        <gl-form-group label="Required approvals" label-for="p-approvals" description="Number of approvals required before a merge request can be merged (0 = optional).">
          <gl-form-input id="p-approvals" v-model.number="form.approvals_before_merge" type="number" min="0" max="10" class="gl-w-15" />
        </gl-form-group>
        <gl-form-group label="Approval settings">
          <gl-form-checkbox v-model="form.merge_requests_author_approval">Allow the merge request author to approve it</gl-form-checkbox>
          <gl-form-checkbox v-model="form.reset_approvals_on_push">Remove all approvals when commits are added to the source branch</gl-form-checkbox>
        </gl-form-group>
        <gl-button type="submit" variant="confirm" :loading="saving">Save changes</gl-button>
      </gl-form>
      <h3 class="gl-mb-1 gl-mt-6 gl-text-base">Approval rules</h3>
      <p class="gl-text-subtle">Each rule names who can approve and how many approvals it needs; all rules must be satisfied before merging.</p>
      <approval-rules ref="rules" :project="project" />
    </settings-block>

    <settings-block v-if="isOwner" title="Advanced" description="Change the path, transfer the project to another namespace, or delete it." danger>
      <div class="settings-row">
        <h3>Change path</h3>
        <p class="gl-text-subtle">Changing the path changes the URL and the Git remote. Clones must update their remote URL.</p>
        <gl-form class="gl-flex gl-flex-wrap gl-items-end gl-gap-3" @submit.prevent="rename">
          <gl-form-group label="Path" label-for="p-path" class="gl-mb-0">
            <gl-form-input-group id="p-path" v-model="path">
              <template #prepend>
                <gl-input-group-text>{{ session.externalUrl }}/{{ project.namespace ? project.namespace.full_path : '' }}/</gl-input-group-text>
              </template>
            </gl-form-input-group>
          </gl-form-group>
          <gl-button type="submit" variant="danger" :loading="renaming" :disabled="!path.trim() || path === project.path">Change path</gl-button>
        </gl-form>
      </div>
      <div class="settings-row">
        <h3>Transfer project</h3>
        <p class="gl-text-subtle">Move the project to another namespace where you can create projects. Its URL and Git remote change; clones must update their remote URL.</p>
        <gl-form class="gl-flex gl-flex-wrap gl-items-end gl-gap-3" @submit.prevent="transfer">
          <gl-form-group label="New namespace" label-for="p-transfer" class="gl-mb-0">
            <namespace-select id="p-transfer" v-model="transferTo" :exclude="project.namespace ? project.namespace.id : null" placeholder="Select a namespace" @selected="transferNs = $event" />
          </gl-form-group>
          <gl-button type="submit" variant="danger" :loading="transferring" :disabled="!transferTo">Transfer project</gl-button>
        </gl-form>
      </div>
      <div class="settings-row">
        <h3>Delete project</h3>
        <p>This action deletes the repository, issues, merge requests, pipelines and all related resources. It cannot be undone.</p>
        <gl-button variant="danger" @click="showDelete = true">Delete project</gl-button>
      </div>
      <gl-modal
        v-model="showDelete"
        modal-id="delete-project"
        title="Are you absolutely sure?"
        :action-primary="{ text: 'Yes, delete project', attributes: { variant: 'danger', disabled: confirmText !== project.path_with_namespace, loading: deleting } }"
        :action-cancel="{ text: 'Cancel' }"
        @primary.prevent="remove"
      >
        <p>Enter the following to confirm: <code>{{ project.path_with_namespace }}</code></p>
        <gl-form-input v-model="confirmText" aria-label="Project path confirmation" />
        <p v-if="deleteError" class="gl-mt-3 gl-text-danger">{{ deleteError }}</p>
      </gl-modal>
    </settings-block>
  </div>
</template>

<script>
import {
  GlAlert, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText, GlModal,
} from '@gitlab/ui';
import { api } from '../../../api';
import ApprovalRules from '../../../components/ApprovalRules.vue';
import AvatarPicker from '../../../components/AvatarPicker.vue';
import NamespaceSelect from '../../../components/NamespaceSelect.vue';
import RefSelector from '../../../components/RefSelector.vue';
import SettingsBlock from '../../../components/SettingsBlock.vue';
import { confirmAction } from '../../../confirm';
import { session } from '../../../session';
import { accessLevel, ACCESS, projectApi } from '../../../utils';

const FIELDS = [
  'name', 'description', 'visibility', 'default_branch', 'lfs_enabled', 'merge_method', 'squash_option',
  'only_allow_merge_if_pipeline_succeeds', 'only_allow_merge_if_all_discussions_are_resolved',
  'remove_source_branch_after_merge', 'approvals_before_merge', 'merge_requests_author_approval', 'reset_approvals_on_push',
];

export default {
  name: 'ProjectSettingsGeneral',
  components: {
    ApprovalRules, AvatarPicker, GlAlert, GlButton, GlForm, GlFormCheckbox, GlFormGroup, GlFormInput, GlFormInputGroup, GlFormRadioGroup, GlFormTextarea, GlInputGroupText, GlModal, NamespaceSelect, RefSelector, SettingsBlock,
  },
  props: { project: { type: Object, required: true } },
  data() {
    const form = Object.fromEntries(FIELDS.map((f) => [f, this.project[f]]));
    form.description = form.description || '';
    if (!['ff', 'rebase_merge'].includes(form.merge_method)) form.merge_method = 'merge';
    form.squash_option = form.squash_option || 'default_off';
    form.approvals_before_merge = Number(form.approvals_before_merge) || 0;
    return {
      session, form, path: this.project.path, saving: false, saved: false, renaming: false, error: '',
      showDelete: false, confirmText: '', deleting: false, deleteError: '', transferTo: null, transferNs: null, transferring: false,
      visibilities: [
        { value: 'private', text: 'Private: only project members can see it' },
        { value: 'internal', text: 'Internal: any signed-in user can see it' },
        { value: 'public', text: 'Public: anyone can see it, without signing in' },
      ],
      mergeMethods: [
        { value: 'merge', text: 'Merge commit: every merge creates a merge commit' },
        { value: 'rebase_merge', text: 'Merge commit with semi-linear history: every merge creates a merge commit; merging requires a rebased source branch' },
        { value: 'ff', text: 'Fast-forward merge: no merge commits; merging requires a rebased source branch' },
      ],
      squashOptions: [
        { value: 'never', text: 'Do not allow' },
        { value: 'default_off', text: 'Allow (off by default)' },
        { value: 'default_on', text: 'Encourage (on by default)' },
        { value: 'always', text: 'Require' },
      ],
    };
  },
  computed: {
    isOwner() {
      return accessLevel(this.project) >= ACCESS.OWNER;
    },
  },
  methods: {
    async save() {
      this.saving = true;
      this.error = '';
      this.saved = false;
      const body = { ...this.form };
      if (!this.isOwner) delete body.visibility;
      if (!body.default_branch) delete body.default_branch;
      // The JSON value is ANDed with the instance setting: send it only when changed.
      if (body.lfs_enabled === this.project.lfs_enabled) delete body.lfs_enabled;
      try {
        this.$emit('project-updated', await api.put(projectApi(this.project), body));
        this.saved = true;
        this.$refs.rules.load(); // "Required approvals" is the any_approver rule
      } catch (e) {
        this.error = e.message;
      } finally {
        this.saving = false;
      }
    },
    async rename() {
      this.renaming = true;
      this.error = '';
      try {
        this.$emit('project-updated', await api.put(projectApi(this.project), { path: this.path.trim() }));
        this.saved = true;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.renaming = false;
      }
    },
    async transfer() {
      const to = this.transferNs ? this.transferNs.full_path : '';
      const body = `Move ${this.project.path_with_namespace} to ${to}/${this.project.path}? Clones must update their remote URL.`;
      if (!(await confirmAction({ title: 'Transfer project', body, ok: 'Transfer project' }))) return;
      this.transferring = true;
      this.error = '';
      try {
        this.$emit('project-updated', await api.put(projectApi(this.project, '/transfer'), { namespace: this.transferTo }));
        this.transferTo = null;
        this.saved = true;
      } catch (e) {
        this.error = e.message;
      } finally {
        this.transferring = false;
      }
    },
    async remove() {
      if (this.confirmText !== this.project.path_with_namespace) return;
      this.deleting = true;
      this.deleteError = '';
      try {
        await api.del(projectApi(this.project));
        this.showDelete = false;
        this.$router.push('/dashboard/projects').catch(() => {});
      } catch (e) {
        this.deleteError = e.message;
      } finally {
        this.deleting = false;
      }
    },
  },
};
</script>
