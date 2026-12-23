import { render, screen } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import ModelScoresPanel from './ModelScoresPanel'
import type { ModelScoresResponse } from '../hooks/use-api'

let data: ModelScoresResponse
vi.mock('../hooks/use-api', () => ({ useModelScores: () => ({ data }) }))
vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string, values?: Record<string, unknown>) => `${key} ${JSON.stringify(values ?? {})}` }),
}))

describe('the model roster', () => {
  it('shows each model with state, price, record on the kind of work and reason, without the leaderboards', () => {
    data = {
      available: false,
      workloads: {},
      profiles: [],
      roster: {
        mode: 'auto',
        priceCeiling: 12,
        ceilingFrom: 'configured models',
        candidates: [
          { seat: 'alpha', model: 'lantern-1', state: 'configured', price: 12, kinds: { implementation: { n: 7, label: 'good' } } },
          { seat: 'alpha', model: 'lantern-2', state: 'rejected', price: 'unknown', failedCheck: 'tool', reason: 'no tool call' },
        ],
      },
    }

    render(<ModelScoresPanel />)

    expect(screen.getByText('alpha/lantern-1')).toBeInTheDocument()
    expect(screen.getByText('$12')).toBeInTheDocument()
    expect(screen.getByText('good, n=7')).toBeInTheDocument()
    expect(screen.getByText('unproven, n=0')).toBeInTheDocument()
    expect(screen.getByText(/routing\.priceUnknown/)).toBeInTheDocument()
    expect(screen.getByText('tool: no tool call')).toBeInTheDocument()
    expect(screen.getByText(/routing\.modelRosterDesc/).textContent).toContain('"ceiling":12')
    expect(screen.queryByText(/routing\.modelLeaderboards /)).not.toBeInTheDocument()
  })

  it('shows nothing without the dynamic store or model selection', () => {
    data = { available: false, workloads: {}, profiles: [] }

    const { container } = render(<ModelScoresPanel />)

    expect(container).toBeEmptyDOMElement()
  })
})
