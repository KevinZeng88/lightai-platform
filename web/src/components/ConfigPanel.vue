<template>
  <section class="panel-header">
    <div>
      <h2>平台配置</h2>
      <p>全局 Agent 策略、节点覆盖、采集器登记、历史指标清理等配置。</p>
    </div>
    <el-button :loading="loading" @click="loadData">全部刷新</el-button>
  </section>

  <el-alert v-if="error" :title="error" type="error" show-icon class="alert" />

  <el-alert
    title="Server 地址、节点标识、state 文件和本地 health 监听属于 Agent bootstrap，修改后需要重启 Agent；本页策略支持在线重新下发。"
    type="info"
    show-icon
    class="alert"
  />

  <el-collapse v-model="activeCollapse" class="config-collapse">
    <!-- 全局默认策略 -->
    <el-collapse-item name="global">
      <template #title>
        <span class="collapse-title">全局默认策略</span>
        <el-button size="small" :loading="policyLoading" @click.stop="loadPolicy">刷新</el-button>
      </template>
      <el-alert v-if="policyError" :title="policyError" type="error" show-icon class="alert" />
      <el-form label-width="170px" class="config-form">
        <PolicyFields v-model="globalForm" :allow-inherit="false" />
        <el-form-item>
          <el-button v-if="role === 'admin'" type="primary" :loading="savingGlobal" @click="saveGlobal">保存全局策略</el-button>
          <span class="muted">版本：{{ policies?.global.version ?? '-' }}</span>
        </el-form-item>
      </el-form>
    </el-collapse-item>

    <!-- 节点覆盖策略 -->
    <el-collapse-item name="node">
      <template #title>
        <span class="collapse-title">节点覆盖策略</span>
        <el-button size="small" :loading="nodeLoading" @click.stop="loadNodePolicy">刷新</el-button>
      </template>
      <el-alert v-if="nodeError" :title="nodeError" type="error" show-icon class="alert" />
      <el-form-item label="选择节点" label-width="100px">
        <el-select v-model="selectedNodeId" filterable placeholder="选择节点" class="node-config-select" @change="syncNodeForm">
          <el-option v-for="node in nodes" :key="node.id" :label="node.name" :value="node.id" />
        </el-select>
      </el-form-item>

      <template v-if="selectedNode">
        <el-form label-width="170px" class="config-form">
          <PolicyFields v-model="nodeForm" :allow-inherit="true" />
          <el-form-item>
          <el-button v-if="role === 'admin' || role === 'operator'" type="primary" :loading="savingNode" @click="saveNode">保存节点覆盖</el-button>
            <span class="muted">留空表示继承全局默认；保存后 Agent 会通过主动控制通道获取最新有效配置。</span>
          </el-form-item>
        </el-form>

        <h4>最终生效配置 · {{ selectedNode.name }}</h4>
        <div class="detail-grid">
          <div><span class="muted">同步状态</span><p>{{ syncLabel(selectedNode.config_sync_status) }} / {{ selectedNode.applied_status }}</p></div>
          <div><span class="muted">期望版本</span><p>{{ selectedNode.desired_runtime_config.config_version }}</p></div>
          <div><span class="muted">Agent 上报版本</span><p>{{ selectedNode.effective_runtime_config?.config_version ?? '-' }}</p></div>
          <div><span class="muted">心跳 / 任务拉取</span><p>{{ selectedNode.desired_runtime_config.heartbeat_interval_secs }}s / {{ selectedNode.desired_runtime_config.task_poll_interval_secs }}s</p></div>
          <div><span class="muted">配置刷新 / 采样</span><p>{{ selectedNode.desired_runtime_config.config_refresh_interval_secs }}s / {{ selectedNode.desired_runtime_config.metrics_sample_interval_secs }}s</p></div>
          <div><span class="muted">日志级别</span><p>{{ selectedNode.desired_runtime_config.logging.level }}</p></div>
          <div><span class="muted">日志轮转</span><p>{{ selectedNode.desired_runtime_config.logging.max_size_mb }} MB / {{ selectedNode.desired_runtime_config.logging.max_files }} 个 / {{ selectedNode.desired_runtime_config.logging.retention_days }} 天</p></div>
          <div class="wide-detail"><span class="muted">GPU collectors</span><p>{{ selectedNode.desired_runtime_config.gpu_collectors.mode }} · enabled={{ selectedNode.desired_runtime_config.gpu_collectors.enabled.join(', ') || '-' }} · disabled={{ selectedNode.desired_runtime_config.gpu_collectors.disabled.join(', ') || '-' }}</p></div>
          <div class="wide-detail"><span class="muted">Requires restart</span><p>{{ selectedNode.requires_restart_fields.join(', ') || '无' }}</p></div>
          <div class="wide-detail"><span class="muted">最近错误</span><p>{{ selectedNode.last_apply_error || '无' }}</p></div>
        </div>
      </template>
    </el-collapse-item>

    <!-- 采集器登记 -->
    <el-collapse-item name="collectors">
      <template #title>
        <span class="collapse-title">采集器登记</span>
        <el-button size="small" :loading="collectorLoading" @click.stop="refreshCollector">刷新</el-button>
      </template>
      <CollectorRegistryPanel ref="collectorPanel" :role="role" />
    </el-collapse-item>

    <!-- 安全设置 -->
    <el-collapse-item name="security">
      <template #title>
        <span class="collapse-title">安全设置</span>
        <el-button size="small" :loading="securityLoading" @click.stop="loadSecurity">刷新</el-button>
      </template>
      <el-alert v-if="securityError" :title="securityError" type="error" show-icon class="alert" />

      <!-- 基础访问信息 -->
      <el-card shadow="never" class="security-card">
        <template #header>基础访问信息</template>
        <el-descriptions :column="2" border size="small">
          <el-descriptions-item label="HTTPS 服务" :span="2">已启用，监听端口 18443</el-descriptions-item>
          <el-descriptions-item label="推荐访问地址" :span="2">
            <code>https://&lt;服务器地址&gt;:18443/</code>
          </el-descriptions-item>
          <el-descriptions-item label="HTTP 服务" :span="2">默认关闭（仅用于本机排障，不建议对外启用）</el-descriptions-item>
        </el-descriptions>
      </el-card>

      <!-- CA 证书 -->
      <el-card shadow="never" class="security-card">
        <template #header>CA 证书</template>
        <template v-if="securityStatus?.ca_fingerprint">
          <p class="security-fp-label">CA SHA256 指纹</p>
          <div class="security-fp-row">
            <code class="security-fp-short">{{ securityStatus!.ca_fingerprint!.slice(0, 16) }}...{{ securityStatus!.ca_fingerprint!.slice(-16) }}</code>
            <el-button size="small" @click="copyFingerprint">复制完整指纹</el-button>
          </div>
          <div style="margin-top:8px">
            <el-button size="small" type="primary" @click="downloadCa">
              下载 CA 证书
            </el-button>
          </div>
          <el-alert type="info" show-icon :closable="false" class="security-note">
            ca.crt 可分发给 Agent 机器；ca.key 和 server.key 不可分发。
          </el-alert>
        </template>
        <template v-else>
          <el-alert title="CA 证书未安装" type="warning" show-icon :closable="false" />
        </template>
      </el-card>

      <!-- 初始化状态 -->
      <el-card shadow="never" class="security-card">
        <template #header>系统初始化</template>
        <el-alert
          v-if="securityStatus"
          :title="securityStatus.setup_required ? '系统尚未初始化' : '系统已完成管理员初始化'"
          :type="securityStatus.setup_required ? 'warning' : 'success'"
          show-icon
          :closable="false"
          :description="securityStatus.setup_required ? '请使用初始化口令创建第一个管理员账号' : '管理员已存在，可通过登录页面访问控制台'"
        />
      </el-card>

      <!-- Agent 安全说明 -->
      <el-card shadow="never" class="security-card">
        <template #header>Agent 安全说明</template>
        <ul class="security-notes">
          <li>Agent 首次安装时会下载 ca.crt，安装时需要核对 CA 指纹。</li>
          <li>Agent 注册成功后使用 per-agent Bearer token 进行后续通信。</li>
          <li>当前版本不使用 Agent 安装码，适合可信内网或客户测试网段。</li>
          <li>不建议将 18443 端口暴露到公网。</li>
        </ul>
      </el-card>
    </el-collapse-item>

    <!-- 角色与权限说明 -->
    <el-collapse-item title="角色与权限说明" name="roles">
      <el-table :data="roleDescriptions" border size="small">
        <el-table-column prop="role" label="角色" width="180" />
        <el-table-column prop="desc" label="权限说明" />
      </el-table>
      <el-alert
        title="当前 MVP 使用固定三角色，暂不支持自定义角色。后续如需扩展权限模型，将结合 API Key、租户和计费统一设计。"
        type="info"
        show-icon
        class="alert"
      />
    </el-collapse-item>
  </el-collapse>
</template>

<script setup lang="ts">
import { computed, defineComponent, h, onMounted, ref, watch } from 'vue'
import { ElFormItem } from 'element-plus/es/components/form/index'
import { ElInput } from 'element-plus/es/components/input/index'
import { ElInputNumber } from 'element-plus/es/components/input-number/index'
import { ElMessage } from 'element-plus/es/components/message/index'
import {
  fetchAgentConfigPolicies,
  fetchNodes,
  fetchSecurityStatus,
  updateGlobalAgentConfigPolicy,
  updateNodeAgentConfigPolicy
} from '../api'
import type { SecurityStatus } from '../api'
import type { AgentRuntimeConfigPoliciesResponse, AgentRuntimeConfigPatch, NodeStatus } from '../types'
import CollectorRegistryPanel from './CollectorRegistryPanel.vue'

const props = defineProps<{ role: string }>()

const activeCollapse = ref(['collectors', 'security'])

// Load security status on mount
onMounted(() => { loadSecurity() })

const roleDescriptions = [
  { role: '管理员 admin', desc: '拥有系统管理权限，可管理用户、用户组、Agent 配置、collector registry、Trash 物理清理、模型、Runtime、实例、审计等全部能力。' },
  { role: '运维 operator', desc: '负责日常运维操作，可管理模型、Runtime、实例启停、状态检查和日志查看，但不能管理用户和关键系统设置。' },
  { role: '只读 viewer', desc: '只读查看节点、GPU、模型、Runtime、实例、日志和配置摘要，不执行写操作。' },
]

const emptyPolicy = (): AgentRuntimeConfigPatch => ({
  heartbeat_interval_secs: null,
  task_poll_interval_secs: null,
  config_refresh_interval_secs: null,
  metrics_sample_interval_secs: null,
  command_timeout_secs: null,
  environment_check_timeout_secs: null,
  allowed_model_dirs: null,
  collector_timeout_secs: null,
  collector_max_output_bytes: null,
  logging: {},
  gpu_collectors: {}
})

const PolicyFields = defineComponent({
  props: {
    modelValue: { type: Object, required: true },
    allowInherit: { type: Boolean, default: true }
  },
  emits: ['update:modelValue'],
  setup(props, { emit }) {
    function update(key: keyof AgentRuntimeConfigPatch, value: unknown) {
      emit('update:modelValue', { ...(props.modelValue as AgentRuntimeConfigPatch), [key]: value })
    }
    function updateSection(section: 'logging' | 'gpu_collectors', key: string, value: unknown) {
      const policy = props.modelValue as AgentRuntimeConfigPatch
      update(section, { ...(policy[section] ?? {}), [key]: value })
    }
    function numberField(label: string, key: keyof AgentRuntimeConfigPatch) {
      return h(ElFormItem, { label }, () =>
        h(ElInputNumber, {
          modelValue: (props.modelValue as AgentRuntimeConfigPatch)[key] as number | null,
          min: 1,
          controlsPosition: 'right',
          placeholder: props.allowInherit ? '继承' : '填写默认值',
          onChange: (value: number | undefined) => update(key, value ?? null)
        })
      )
    }
    return () => [
      numberField('心跳间隔（秒）', 'heartbeat_interval_secs'),
      numberField('任务拉取间隔（秒）', 'task_poll_interval_secs'),
      numberField('配置刷新间隔（秒）', 'config_refresh_interval_secs'),
      numberField('指标采样间隔（秒）', 'metrics_sample_interval_secs'),
      numberField('命令超时（秒）', 'command_timeout_secs'),
      numberField('环境检查超时（秒）', 'environment_check_timeout_secs'),
      h(ElFormItem, { label: 'Allowed dirs' }, () =>
        h(ElInput, {
          modelValue: ((props.modelValue as AgentRuntimeConfigPatch).allowed_model_dirs ?? []).join('\n'),
          type: 'textarea',
          rows: 3,
          placeholder: props.allowInherit ? '每行一个绝对路径；留空表示继承' : '每行一个绝对路径',
          onInput: (value: string) =>
            update(
              'allowed_model_dirs',
              value
                .split('\n')
                .map((item) => item.trim())
                .filter(Boolean)
            )
        })
      ),
      numberField('采集器超时（秒）', 'collector_timeout_secs'),
      numberField('采集器输出上限', 'collector_max_output_bytes'),
      h(ElFormItem, { label: '日志级别' }, () =>
        h(ElInput, {
          modelValue: (props.modelValue as AgentRuntimeConfigPatch).logging?.level ?? '',
          placeholder: 'error / warn / info / debug',
          onInput: (value: string) => updateSection('logging', 'level', value.trim() || null)
        })
      ),
      h(ElFormItem, { label: 'GPU 模式' }, () =>
        h(ElInput, {
          modelValue: (props.modelValue as AgentRuntimeConfigPatch).gpu_collectors?.mode ?? '',
          placeholder: 'explicit / auto',
          onInput: (value: string) => updateSection('gpu_collectors', 'mode', value.trim() || null)
        })
      ),
      ...(['max_size_mb', 'retention_days', 'max_files'] as const).map((key) =>
        h(ElFormItem, { label: `日志 ${key}` }, () =>
          h(ElInputNumber, {
            modelValue: (props.modelValue as AgentRuntimeConfigPatch).logging?.[key] ?? null,
            min: 1,
            onChange: (value: number | undefined) => updateSection('logging', key, value ?? null)
          })
        )
      ),
      ...(['enabled', 'disabled'] as const).map((key) =>
        h(ElFormItem, { label: `Collectors ${key}` }, () =>
          h(ElInput, {
            modelValue: ((props.modelValue as AgentRuntimeConfigPatch).gpu_collectors?.[key] ?? []).join(','),
            placeholder: 'metax,nvidia-wsl',
            onInput: (value: string) => updateSection('gpu_collectors', key, value.split(',').map((item) => item.trim()).filter(Boolean))
          })
        )
      ),
      h(ElFormItem, { label: 'Collector env JSON' }, () =>
        h(ElInput, {
          modelValue: JSON.stringify((props.modelValue as AgentRuntimeConfigPatch).gpu_collectors?.env ?? {}, null, 2),
          type: 'textarea',
          rows: 4,
          onChange: (value: string) => {
            try { updateSection('gpu_collectors', 'env', JSON.parse(value || '{}')) } catch { ElMessage.error('Collector env 必须是合法 JSON') }
          }
        })
      )
    ]
  }
})

// ── State ──

const nodes = ref<NodeStatus[]>([])
const policies = ref<AgentRuntimeConfigPoliciesResponse>()
const selectedNodeId = ref('')
const globalForm = ref<AgentRuntimeConfigPatch>(emptyPolicy())
const nodeForm = ref<AgentRuntimeConfigPatch>(emptyPolicy())

// Per-section loading/error
const loading = ref(false)
const error = ref('')
const policyLoading = ref(false)
const policyError = ref('')
const nodeLoading = ref(false)
const nodeError = ref('')
const collectorLoading = ref(false)
const securityLoading = ref(false)
const securityError = ref('')
const securityStatus = ref<SecurityStatus | null>(null)
const savingGlobal = ref(false)
const savingNode = ref(false)

const collectorPanel = ref<InstanceType<typeof CollectorRegistryPanel> | null>(null)

const selectedNode = computed(() => nodes.value.find((node) => node.id === selectedNodeId.value))

// ── Section loaders ──

async function loadPolicy() {
  policyLoading.value = true
  policyError.value = ''
  try {
    const nextPolicies = await fetchAgentConfigPolicies()
    policies.value = nextPolicies
    globalForm.value = policyFromConfig(nextPolicies.global.desired_runtime_config)
    ElMessage.success('策略已刷新')
  } catch (err) {
    policyError.value = err instanceof Error ? err.message : '加载策略失败'
  } finally {
    policyLoading.value = false
  }
}

async function loadNodePolicy() {
  nodeLoading.value = true
  nodeError.value = ''
  try {
    const [nextNodes, nextPolicies] = await Promise.all([fetchNodes(), fetchAgentConfigPolicies()])
    nodes.value = nextNodes
    policies.value = nextPolicies
    if (!selectedNodeId.value) selectedNodeId.value = nextNodes[0]?.id ?? ''
    syncNodeForm()
    ElMessage.success('节点策略已刷新')
  } catch (err) {
    nodeError.value = err instanceof Error ? err.message : '加载节点策略失败'
  } finally {
    nodeLoading.value = false
  }
}

function refreshCollector() {
  collectorLoading.value = true
  try {
    collectorPanel.value?.refresh?.()
  } finally {
    setTimeout(() => { collectorLoading.value = false }, 300)
  }
}

async function loadSecurity() {
  securityLoading.value = true
  securityError.value = ''
  try {
    securityStatus.value = await fetchSecurityStatus()
  } catch (err) {
    securityError.value = err instanceof Error ? err.message : '加载安全设置失败'
  } finally {
    securityLoading.value = false
  }
}

async function copyFingerprint() {
  if (!securityStatus.value?.ca_fingerprint) return
  try {
    await navigator.clipboard.writeText(securityStatus.value.ca_fingerprint)
    ElMessage.success('CA 指纹已复制到剪贴板')
  } catch {
    ElMessage.error('复制失败，请手动选择并复制')
  }
}

function downloadCa() {
  if (!securityStatus.value?.ca_download_url) return
  const link = document.createElement('a')
  link.href = securityStatus.value.ca_download_url
  link.download = 'ca.crt'
  link.click()
}

// ── Global loader (used by "全部刷新" button) ──

async function loadData() {
  loading.value = true
  error.value = ''
  try {
    const [nextNodes, nextPolicies] = await Promise.all([fetchNodes(), fetchAgentConfigPolicies()])
    nodes.value = nextNodes
    policies.value = nextPolicies
    globalForm.value = policyFromConfig(nextPolicies.global.desired_runtime_config)
    if (!selectedNodeId.value) selectedNodeId.value = nextNodes[0]?.id ?? ''
    syncNodeForm()
  } catch (err) {
    error.value = err instanceof Error ? err.message : '加载配置失败'
  } finally {
    loading.value = false
  }
}

function syncNodeForm() {
  const policy = policies.value?.nodes.find((item) => item.node_id === selectedNodeId.value)?.policy
  nodeForm.value = { ...emptyPolicy(), ...(policy ?? {}) }
}

// ── Save functions ──

async function saveGlobal() {
  savingGlobal.value = true
  try {
    await updateGlobalAgentConfigPolicy(normalizePolicy(globalForm.value))
    ElMessage.success('全局策略已保存')
    await loadPolicy()
  } catch (err) {
    ElMessage.error(err instanceof Error ? err.message : '保存失败')
  } finally {
    savingGlobal.value = false
  }
}

async function saveNode() {
  if (!selectedNodeId.value) return
  savingNode.value = true
  try {
    await updateNodeAgentConfigPolicy(selectedNodeId.value, normalizePolicy(nodeForm.value))
    ElMessage.success('节点覆盖策略已保存')
    await loadNodePolicy()
  } catch (err) {
    ElMessage.error(err instanceof Error ? err.message : '保存失败')
  } finally {
    savingNode.value = false
  }
}

// ── Helpers ──

function policyFromConfig(config: NodeStatus['desired_runtime_config']): AgentRuntimeConfigPatch {
  return {
    heartbeat_interval_secs: config.heartbeat_interval_secs,
    task_poll_interval_secs: config.task_poll_interval_secs,
    config_refresh_interval_secs: config.config_refresh_interval_secs,
    metrics_sample_interval_secs: config.metrics_sample_interval_secs,
    command_timeout_secs: config.command_timeout_secs,
    environment_check_timeout_secs: config.environment_check_timeout_secs,
    allowed_model_dirs: config.allowed_model_dirs,
    collector_timeout_secs: config.collector_timeout_secs,
    collector_max_output_bytes: config.collector_max_output_bytes,
    logging: { ...config.logging },
    gpu_collectors: { ...config.gpu_collectors }
  }
}

function normalizePolicy(policy: AgentRuntimeConfigPatch) {
  return Object.fromEntries(
    Object.entries(policy).filter(([, value]) => {
      if (Array.isArray(value)) return value.length > 0
      return value !== null && value !== ''
    })
  )
}

function syncLabel(status: string) {
  if (status === 'synced') return '已同步'
  if (status === 'out_of_sync') return '待同步'
  return '待上报'
}

watch(selectedNodeId, syncNodeForm)
onMounted(loadData)
defineExpose({ refresh: loadData })
</script>

<style scoped>
.config-collapse {
  margin-top: 12px;
}
.collapse-title {
  flex: 1;
}
.detail-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
  gap: 8px 16px;
  margin-top: 12px;
}
.wide-detail {
  grid-column: span 2;
}
.muted {
  color: #909399;
  font-size: 12px;
}
h4 {
  margin-top: 16px;
  margin-bottom: 8px;
}

.security-card {
  margin-bottom: 12px;
}

.security-fp-label {
  font-size: 13px;
  color: #606266;
  margin-bottom: 4px;
}

.security-fp-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.security-fp-short {
  font-size: 12px;
  background: #f5f7fa;
  padding: 4px 8px;
  border-radius: 4px;
  word-break: break-all;
}

.security-note {
  margin-top: 8px;
}

.security-notes {
  margin: 0;
  padding-left: 16px;
  font-size: 13px;
  color: #606266;
}
.security-notes li {
  margin-bottom: 4px;
}
</style>
