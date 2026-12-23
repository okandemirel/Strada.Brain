import { useQuery } from '@tanstack/react-query'
import { fetchJson } from '../utils/api'
import type { BuildStatus } from '../types/build-status'

// ---------------------------------------------------------------------------
// Shared fetcher -- reuses the existing fetchJson utility but throws on null
// so TanStack Query can track errors properly.
// ---------------------------------------------------------------------------

async function fetchApi<T>(url: string): Promise<T> {
  const data = await fetchJson<T>(url)
  if (data === null) {
    throw new Error(`No data returned from ${url}`)
  }
  return data
}

// ---------------------------------------------------------------------------
// Response types
// ---------------------------------------------------------------------------

interface ConfigResponse {
  config: Record<string, unknown>
  entries?: Array<{ key: string; value: unknown; category: string; tier: string; description: string }>
  summary?: { core: number; advanced: number; experimental: number }
}

interface ToolsResponse {
  tools: Array<{
    name: string
    description: string
    type: string
    installed?: boolean
    available?: boolean
    requiresBridge?: boolean
    readOnly?: boolean
    availabilityReason?: string
    paramCount?: number
    dangerous?: boolean
    requiresConfirmation?: boolean
    category?: string
    dependencies?: string[]
    controlPlaneOnly?: boolean
  }>
  count?: number
  callCounts?: Record<string, number>
  errorCounts?: Record<string, number>
  recentErrors?: Record<string, Array<{ message: string; timestamp: number }>>
  /** @deprecated Use callCounts/errorCounts from the enriched response instead */
  toolCallCounts?: Record<string, number>
  /** @deprecated Use callCounts/errorCounts from the enriched response instead */
  toolErrorCounts?: Record<string, number>
}

interface ChannelsResponse {
  channels: Array<{
    name: string
    type: string
    enabled: boolean
    healthy: boolean
    detail?: string
  }>
}

interface HealthResponse {
  status: string
  timestamp: string
  channel: string
  uptime: number
  clients: number
}

interface SessionsResponse {
  sessions: Array<{
    id: string
    channel: string
    agentId?: string
    startedAt: number
    lastActivity: number
    messageCount?: number
  }>
}

interface MetricsResponse {
  uptime: number
  totalMessages: number
  totalTokens: { input: number; output: number }
  activeSessions: number
  recentTokenUsage: Array<{ input: number; output: number; timestamp: number }>
  toolCallCounts: Record<string, number>
  toolErrorCounts: Record<string, number>
  providerName: string
  memoryStats: { totalEntries: number; hasAnalysisCache: boolean } | null
  readOnlyMode: boolean
  securityStats: { secretsSanitized: number; toolsBlocked: number } | null
}

interface LogEntry {
  timestamp: string
  level: string
  message: string
  module?: string
}

type LogsResponse = { logs: LogEntry[] } | LogEntry[]

interface AgentsResponse {
  enabled: boolean
  agents?: Array<{
    id: string
    key: string
    channelType: string
    status: string
    createdAt: number
    lastActivity: number
    budgetCapUsd?: number
  }>
  activeCount?: number
  globalBudget?: { usedUsd: number; limitUsd?: number; pct: number }
}

interface DelegationsResponse {
  enabled: boolean
  active?: Array<{ subAgentId: string; type: string; startedAt: number }>
  history?: unknown[]
  stats?: Array<{
    type: string
    count: number
    avgDurationMs: number
    avgCostUsd: number
    successRate: number
  }>
}

interface ConsolidationResponse {
  enabled: boolean
  perTier?: Record<string, { clustered: number; pending: number; total: number }>
  lifetimeSavings?: number
  totalRuns?: number
  totalCostUsd?: number
}

interface DeploymentResponse {
  enabled: boolean
  stats?: {
    totalDeployments: number
    successful: number
    failed: number
    circuitBreakerState: string
  }
  history?: unknown[]
}

interface MaintenanceResponse {
  decay?: {
    enabled: boolean
    tiers?: Record<string, unknown>
    exemptDomains?: string[]
    totalExempt?: number
  }
  pruning?: {
    retentionDays: number
    lastPrunedCount: number
  }
}

interface PersonalityResponse {
  personality: {
    content?: string
    activeProfile?: string
    profiles?: string[]
    channelOverrides?: Record<string, string>
  } | null
}

interface MemoryStatsResponse {
  memory: {
    totalEntries: number
    hasAnalysisCache: boolean
    entriesByTier?: Record<string, number>
    health?: {
      healthy?: boolean
      issues?: string[]
      indexHealth?: string
      storageUsagePercent?: number
    } | null
  } | null
}

interface TriggerItem {
  id: string
  type: string
  enabled: boolean
  nextRun: number | null
  lastFired: number | null
  fireCount: number
}

interface BudgetResponse {
  global: {
    daily: { usedUsd: number; limitUsd: number; pct: number }
    monthly: { usedUsd: number; limitUsd: number; pct: number }
  }
  breakdown: { daemon: number; agents: number; chat: number; verification: number }
  subLimitStatus: { daemonExceeded: boolean; agentExceeded: Record<string, boolean> }
  config: {
    dailyLimitUsd: number
    monthlyLimitUsd: number
    warnPct: number
    subLimits: { daemonDailyUsd: number; agentDefaultUsd: number; verificationPct: number }
    interactiveTokenBudget?: number
  }
}

interface BudgetHistoryResponse {
  entries: Array<{
    date: string
    daemon: number
    agents: number
    chat: number
    verification: number
    total: number
  }>
}

interface PersonalityProfilesResponse {
  personality: {
    activeProfile?: string
    profiles?: string[]
  } | null
}

interface LearningHealthResponse {
  aggregates: {
    instinctSummary: { total: number; active: number; deprecated: number; permanent: number; proposed: number; avgConfidence: number }
    topPerformers: Array<{ id: string; name: string; confidence: number; status: string }>
    lowPerformers: Array<{ id: string; name: string; confidence: number; status: string }>
    feedbackCounts: { thumbs_up: number; thumbs_down: number; teaching: number; correction: number } | null
    recentFeedback: Array<{ id: string; type: string; content: string | null; createdAt: number }>
  } | null
  runtime: {
    reflection: { totalDone: number; totalOverrides: number; overrideRate: number }
    consensus: { totalVerifications: number; agreementRate: number; disagreements: unknown[] }
    outcome: { totalTracked: number; successRate: number; instinctsUpdated: number }
  }
}

interface LearningDecisionsResponse {
  decisions: Array<{ type: string; outcome: string; timestamp: number }>
}

interface TriggersListResponse {
  triggers: Array<{
    name: string
    type: string
    state: string
    circuitState?: string
    nextRun?: string | null
  }>
}

interface DaemonResponse {
  running: boolean
  configured?: boolean
  intervalMs?: number
  identity: {
    agentName: string
    version: string
    bootCount: number
    firstBoot: string
    lastBoot: string
    continuityHash: string
    mode: string
  } | null
  triggers: Array<{
    name: string
    type: string
    state: string
    circuitState?: string
    nextRun?: string | null
  }>
  budget: {
    usedUsd: number
    limitUsd: number
    pct: number
  }
  approvalQueue?: Array<{ id: string; toolName: string; triggerName?: string; status: string }>
  startupNotices?: string[]
  capabilityManifest?: Record<string, unknown> | null
}

export interface McpStatus {
  installed: boolean
  version: string | null
  toolCount: number
  resourceCount: number
  promptCount: number
  bridgeConfigured: boolean
  bridgeConnected: boolean
  bridgeState: string
  availableToolCount: number
  unavailableToolCount: number
  activeEditorPort?: number | null
  activeEditorProjectName?: string | null
  editorSelectionSource?: string | null
  editorDiscoveryCount?: number
  bridgeUnavailableReason?: string
  lastError?: string
  bridgeProtocolVersion?: string
  bridgeCapabilityMethodCount?: number
}

interface McpStatusResponse {
  installed: boolean
  status: McpStatus | null
}

interface ProvidersResponse {
  active: {
    providerName: string
    model: string
    isDefault: boolean
    selectionMode?: string
    executionPolicyNote?: string
  } | null
  executionPool?: Array<{ name: string; label: string; defaultModel: string }> | null
}

export interface ProviderModelEntry {
  name: string
  models: string[]
  /** True when the catalog snapshot for this provider is past its freshness window. */
  stale?: boolean
  /** Epoch ms the catalog entry was last fetched, when known. */
  fetchedAt?: number
  configured?: boolean
  activeModel?: string
}

interface ProviderModelsResponse {
  providers: ProviderModelEntry[]
}

interface RagStatusResponse {
  status: {
    state: string
    ragEnabled: boolean
    configuredProvider: string
    configuredModel?: string
    configuredDimensions?: number
    resolvedProviderName?: string
    resolutionSource?: string
    activeDimensions?: number
    verified: boolean
    usingHashFallback: boolean
    notice?: string
  }
}

interface AutonomousStatusResponse {
  enabled: boolean
  expiresAt?: number
  remainingMs?: number
}

interface AgentActivityResponse {
  routing: Array<{
    provider: string
    model?: string
    reason: string
    task: { type: string; complexity: string; criticality: string }
    timestamp: number
    catalogSignal?: { freshnessScore: number; alignmentScore: number; stale: boolean; updatedAt?: number }
  }>
  execution?: Array<{
    provider: string
    model?: string
    role: string
    phase: string
    source: string
    reason: string
    task: { type: string; complexity: string; criticality: string }
    timestamp: number
  }>
  outcomes?: Array<{
    provider: string
    model?: string
    role: string
    phase: string
    source: string
    status: string
    reason: string
    task: { type: string; complexity: string; criticality: string }
    timestamp: number
  }>
  phaseScores?: Array<{
    provider: string
    role: string
    phase: string
    sampleSize: number
    score: number
    approvedCount: number
    continuedCount: number
    replannedCount: number
    blockedCount: number
    failedCount: number
    verifierSampleSize: number
    verifierCleanRate: number
    rollbackRate: number
    avgRetryCount: number
    avgTokenCost: number
    repeatedFailureCount: number
    latestTimestamp: number
    latestReason: string
  }>
  artifacts?: Array<{
    id: string
    kind: string
    state: string
    name: string
    description: string
    projectWorldFingerprint?: string
    stats: {
      shadowSampleCount: number
      activeUseCount: number
      cleanCount: number
      retryCount: number
      failureCount: number
      blockerCount: number
    }
    lastStateReason?: string
    updatedAt: number
  }>
  preset?: string
}

interface BootReportResponse {
  bootReport: {
    goldenPath: { channels: string[]; recommendedPreset: string }
    stages: Array<{ id: string; label: string; status: string; detail: string }>
    capabilities: Array<{ id: string; name: string; tier: string; status: string; truth: string; detail: string }>
  } | null
}

export interface SkillEntryResponse {
  manifest: {
    name: string
    version: string
    description: string
    author?: string
    homepage?: string
    capabilities?: string[]
  }
  status: 'active' | 'disabled' | 'gated' | 'error'
  tier: 'workspace' | 'managed' | 'bundled' | 'extra'
  path: string
  gateReason?: string
}

interface SkillsResponse {
  skills: SkillEntryResponse[]
}

// ---------------------------------------------------------------------------
// Individual query hooks
// ---------------------------------------------------------------------------

/** GET /api/config */
export function useConfig() {
  return useQuery<ConfigResponse>({
    queryKey: ['config'],
    queryFn: () => fetchApi<ConfigResponse>('/api/config'),
  })
}

/** GET /api/tools */
export function useTools() {
  return useQuery<ToolsResponse>({
    queryKey: ['tools'],
    queryFn: () => fetchApi<ToolsResponse>('/api/tools'),
    refetchInterval: 10_000,
  })
}

/** GET /api/channels */
export function useChannels() {
  return useQuery<ChannelsResponse>({
    queryKey: ['channels'],
    queryFn: () => fetchApi<ChannelsResponse>('/api/channels'),
    refetchInterval: 10_000,
  })
}

/** GET /health */
export function useHealth() {
  return useQuery<HealthResponse>({
    queryKey: ['health'],
    queryFn: () => fetchApi<HealthResponse>('/health'),
  })
}

/**
 * GET /api/campaign — the measured build status (campaign, guardian). Served by
 * the daemon itself, not the dashboard process, so it works even when the
 * dashboard API is off. A `campaign:status` socket frame refreshes it sooner
 * (see use-dashboard-socket / campaign-store).
 */
export function useCampaignStatus() {
  return useQuery<BuildStatus>({
    queryKey: ['campaign-status'],
    queryFn: () => fetchApi<BuildStatus>('/api/campaign'),
    refetchInterval: 60_000,
    retry: false,
  })
}

/** GET /api/sessions */
export function useSessions() {
  return useQuery<SessionsResponse>({
    queryKey: ['sessions'],
    queryFn: () => fetchApi<SessionsResponse>('/api/sessions'),
    refetchInterval: 10_000,
  })
}

/** GET /api/metrics */
export function useMetrics() {
  return useQuery<MetricsResponse>({
    queryKey: ['metrics'],
    queryFn: () => fetchApi<MetricsResponse>('/api/metrics'),
  })
}

/** GET /api/logs */
export function useLogs() {
  return useQuery<LogsResponse>({
    queryKey: ['logs'],
    queryFn: () => fetchApi<LogsResponse>('/api/logs'),
  })
}

/** GET /api/agents */
export function useAgents() {
  return useQuery<AgentsResponse>({
    queryKey: ['agents'],
    queryFn: () => fetchApi<AgentsResponse>('/api/agents'),
  })
}

/** GET /api/delegations */
export function useDelegations() {
  return useQuery<DelegationsResponse>({
    queryKey: ['delegations'],
    queryFn: () => fetchApi<DelegationsResponse>('/api/delegations'),
  })
}

/** GET /api/consolidation */
export function useConsolidation() {
  return useQuery<ConsolidationResponse>({
    queryKey: ['consolidation'],
    queryFn: () => fetchApi<ConsolidationResponse>('/api/consolidation'),
  })
}

/** GET /api/deployment */
export function useDeployment() {
  return useQuery<DeploymentResponse>({
    queryKey: ['deployment'],
    queryFn: () => fetchApi<DeploymentResponse>('/api/deployment'),
  })
}

/** GET /api/maintenance */
export function useMaintenance() {
  return useQuery<MaintenanceResponse>({
    queryKey: ['maintenance'],
    queryFn: () => fetchApi<MaintenanceResponse>('/api/maintenance'),
  })
}

/** GET /api/personality */
export function usePersonality(chatId?: string | null) {
  const query = chatId ? `?chatId=${encodeURIComponent(chatId)}` : ''
  return useQuery<PersonalityResponse>({
    queryKey: ['personality', chatId ?? 'global'],
    queryFn: () => fetchApi<PersonalityResponse>(`/api/personality${query}`),
    refetchInterval: false, // personality rarely changes; mutations will invalidate
    refetchOnMount: 'always', // ensure fresh data after onboarding or profile switch
  })
}

/** GET /api/memory */
export function useMemoryStats() {
  return useQuery<MemoryStatsResponse>({
    queryKey: ['memory'],
    queryFn: () => fetchApi<MemoryStatsResponse>('/api/memory'),
    refetchInterval: 15_000,
  })
}

/** GET /api/triggers */
export function useTriggers() {
  return useQuery<TriggerItem[]>({
    queryKey: ['triggers'],
    // The server responds with `{ triggers: [...] }`, not a bare array. Unwrap
    // it here so every consumer gets a real TriggerItem[]; tolerate a plain
    // array too in case the endpoint shape ever changes back.
    queryFn: async () => {
      const data = await fetchApi<{ triggers?: TriggerItem[] } | TriggerItem[]>('/api/triggers')
      return Array.isArray(data) ? data : (data?.triggers ?? [])
    },
  })
}

/** GET /api/daemon */
export function useDaemon() {
  return useQuery<DaemonResponse>({
    queryKey: ['daemon'],
    queryFn: () => fetchApi<DaemonResponse>('/api/daemon'),
    refetchInterval: 10_000,
  })
}

/** GET /api/mcp/status */
export function useMcpStatus() {
  return useQuery<McpStatusResponse>({
    queryKey: ['mcp-status'],
    queryFn: () => fetchApi<McpStatusResponse>('/api/mcp/status'),
    refetchInterval: 30_000,
  })
}

/** GET /api/providers/active (requires identity query string) */
export function useProviders(identityQuery: string | null) {
  return useQuery<ProvidersResponse>({
    queryKey: ['providers', identityQuery],
    queryFn: () => fetchApi<ProvidersResponse>(`/api/providers/active?${identityQuery}`),
    enabled: Boolean(identityQuery),
    refetchInterval: 30_000,
  })
}

/**
 * GET /api/providers/models -- live model catalog (cached) for every provider,
 * annotated with freshness metadata (`stale`, `fetchedAt`). Used by the admin
 * providers panel to list available models per provider, falling back to the
 * static catalog when a provider's live list is empty.
 */
export function useProviderModels() {
  return useQuery<ProviderModelsResponse>({
    queryKey: ['provider-models'],
    queryFn: () => fetchApi<ProviderModelsResponse>('/api/providers/models'),
    // Keep the setup wizard, admin panel, and chat model picker in sync with the
    // server-side catalog (which itself auto-refreshes) without a manual refetch.
    refetchInterval: 5 * 60_000,
    refetchOnWindowFocus: true,
  })
}

/** GET /api/rag/status */
export function useRagStatus() {
  return useQuery<RagStatusResponse>({
    queryKey: ['rag-status'],
    queryFn: () => fetchApi<RagStatusResponse>('/api/rag/status'),
    refetchInterval: 30_000,
  })
}

/** GET /api/user/autonomous (requires identity query string) */
export function useAutonomousStatus(identityQuery: string | null) {
  return useQuery<AutonomousStatusResponse>({
    queryKey: ['autonomous', identityQuery],
    queryFn: () => fetchApi<AutonomousStatusResponse>(`/api/user/autonomous?${identityQuery}`),
    enabled: Boolean(identityQuery),
    refetchInterval: 30_000,
  })
}

/** GET /api/agent-activity (requires identity query string) */
export function useAgentActivity(identityQuery: string | null) {
  return useQuery<AgentActivityResponse>({
    queryKey: ['agent-activity', identityQuery],
    queryFn: () => fetchApi<AgentActivityResponse>(`/api/agent-activity?${identityQuery}`),
    enabled: Boolean(identityQuery),
    refetchInterval: 30_000,
  })
}

export interface ModelWorkloadRankingEntry {
  provider: string
  model?: string
  key: string
  score: number
  confidence: number
  drift: number
  observationCount: number
}

export interface DynamicProfileSnapshotEntry {
  key: string
  provider: string
  model?: string
  scores: Record<string, number>
  confidence: Record<string, number>
  observationCount: number
  updatedAt: number
}

export interface ModelRecordSummary {
  n: number
  label: string
}

export interface RosterCandidateEntry {
  seat: string
  model: string
  state: string
  /** Blended $ per million tokens. */
  price: number | 'unknown'
  reason?: string
  failedCheck?: string
  benchedUntil?: number
  kinds?: Record<string, ModelRecordSummary | undefined>
}

/** What model selection knows: the `roster` block of /api/models/scores. */
export interface ModelRosterView {
  mode: 'auto' | 'off'
  priceCeiling: number
  ceilingFrom: string
  candidates: RosterCandidateEntry[]
}

export interface ModelScoresResponse {
  roster?: ModelRosterView
  available: boolean
  workloads: Record<string, ModelWorkloadRankingEntry[]>
  profiles: DynamicProfileSnapshotEntry[]
}

/**
 * GET /api/models/scores -- Tier 2 dynamic, telemetry-blended per-model scores
 * grouped into task leaderboards. De-supported models are pruned server-side.
 */
export function useModelScores() {
  return useQuery<ModelScoresResponse>({
    queryKey: ['model-scores'],
    queryFn: () => fetchApi<ModelScoresResponse>('/api/models/scores'),
    refetchInterval: 30_000,
  })
}

/** GET /api/system/boot */
export function useBootReport() {
  return useQuery<BootReportResponse>({
    queryKey: ['boot-report'],
    queryFn: () => fetchApi<BootReportResponse>('/api/system/boot'),
    refetchInterval: 30_000,
  })
}

/** GET /api/skills */
export function useSkills() {
  return useQuery<SkillsResponse>({
    queryKey: ['skills'],
    queryFn: () => fetchApi<SkillsResponse>('/api/skills'),
    refetchInterval: 15_000,
  })
}

// ---------------------------------------------------------------------------
// Skill registry (marketplace)
// ---------------------------------------------------------------------------

export interface RegistrySkillEntry {
  name: string
  repo: string
  description: string
  tags: string[]
  version: string
  tag?: string
  author?: string
  installed: boolean
}

interface SkillRegistryResponse {
  skills: RegistrySkillEntry[]
}

/** GET /api/skills/registry?q=<query> */
export function useSkillRegistry(query: string) {
  return useQuery<SkillRegistryResponse>({
    queryKey: ['skill-registry', query],
    queryFn: () => fetchApi<SkillRegistryResponse>(`/api/skills/registry?q=${encodeURIComponent(query)}`),
    staleTime: 60_000,
  })
}

/** GET /api/budget */
export function useBudget() {
  return useQuery<BudgetResponse>({
    queryKey: ['budget'],
    queryFn: () => fetchApi<BudgetResponse>('/api/budget'),
    refetchInterval: 30_000,
  })
}

/** GET /api/budget/history?days=<n> */
export function useBudgetHistory(days = 7) {
  return useQuery<BudgetHistoryResponse>({
    queryKey: ['budget-history', days],
    queryFn: () => fetchApi<BudgetHistoryResponse>(`/api/budget/history?days=${days}`),
    refetchInterval: 60_000,
  })
}

/** GET /api/personality (profiles subset) */
export function usePersonalityProfiles() {
  return useQuery<PersonalityProfilesResponse>({
    queryKey: ['personality-profiles'],
    queryFn: () => fetchApi<PersonalityProfilesResponse>('/api/personality'),
  })
}

/** GET /api/learning/health */
export function useLearningHealth() {
  return useQuery<LearningHealthResponse>({
    queryKey: ['learning-health'],
    queryFn: () => fetchApi<LearningHealthResponse>('/api/learning/health'),
    refetchInterval: 30_000,
  })
}

/** GET /api/learning/decisions */
export function useLearningDecisions(limit = 50) {
  return useQuery<LearningDecisionsResponse>({
    queryKey: ['learning-decisions', limit],
    queryFn: () => fetchApi<LearningDecisionsResponse>(`/api/learning/decisions?limit=${limit}`),
    refetchInterval: 30_000,
  })
}

/** GET /api/triggers (detailed list) */
export function useTriggersDetailed() {
  return useQuery<TriggersListResponse>({
    queryKey: ['triggers-detailed'],
    queryFn: () => fetchApi<TriggersListResponse>('/api/triggers'),
    refetchInterval: 30_000,
  })
}
