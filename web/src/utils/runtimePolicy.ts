import type { AgentRuntimeConfigPatch } from '../types'

export function normalizeRuntimePolicy(
  policy: AgentRuntimeConfigPatch
): AgentRuntimeConfigPatch {
  return Object.fromEntries(
    Object.entries(policy)
      .filter(([, value]) => value !== null && value !== '')
      .map(([key, value]) => {
        if (value && typeof value === 'object' && !Array.isArray(value)) {
          const nested = Object.fromEntries(
            Object.entries(value).filter(
              ([, nestedValue]) => nestedValue !== null && nestedValue !== ''
            )
          )
          return [key, nested]
        }
        return [key, value]
      })
      .filter(
        ([, value]) =>
          !(
            value &&
            typeof value === 'object' &&
            !Array.isArray(value) &&
            Object.keys(value).length === 0
          )
      )
  )
}
