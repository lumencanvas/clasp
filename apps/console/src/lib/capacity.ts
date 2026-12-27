// Server sizes and what one relay handles on each, from the Capacity and
// Sizing guide (docs/deployment/capacity.md): measured on DigitalOcean
// droplets in December 2026, or estimated from the measured ones. Keep the
// two in step.

export type Basis = 'measured' | 'estimate'

export interface Size {
  name: string
  cpu: number
  memory: string
  /** Idle-to-light WebSocket clients one relay holds. */
  clients: number
  clientsBasis: Basis
  /** Deliveries a second with a p99 under about 50 ms. */
  deliveries: number
  deliveriesBasis: Basis
  /** Deliveries a second at saturation, everything still delivered. */
  saturation: number
}

export const SIZES: Size[] = [
  { name: '$4 droplet', cpu: 1, memory: '512 MB', clients: 10_000, clientsBasis: 'estimate', deliveries: 40_000, deliveriesBasis: 'estimate', saturation: 80_000 },
  { name: '$6 droplet', cpu: 1, memory: '1 GB', clients: 25_000, clientsBasis: 'measured', deliveries: 49_000, deliveriesBasis: 'measured', saturation: 100_000 },
  { name: '$8 droplet, premium Intel', cpu: 1, memory: '1 GB', clients: 25_000, clientsBasis: 'estimate', deliveries: 60_000, deliveriesBasis: 'estimate', saturation: 120_000 },
  { name: '$12 droplet', cpu: 1, memory: '2 GB', clients: 70_000, clientsBasis: 'estimate', deliveries: 50_000, deliveriesBasis: 'estimate', saturation: 100_000 },
  { name: '$18 droplet', cpu: 2, memory: '2 GB', clients: 70_000, clientsBasis: 'estimate', deliveries: 100_000, deliveriesBasis: 'estimate', saturation: 245_000 },
  { name: '$24 droplet', cpu: 2, memory: '4 GB', clients: 180_000, clientsBasis: 'estimate', deliveries: 100_000, deliveriesBasis: 'measured', saturation: 245_000 },
  { name: '$48 droplet', cpu: 4, memory: '8 GB', clients: 350_000, clientsBasis: 'estimate', deliveries: 200_000, deliveriesBasis: 'estimate', saturation: 450_000 },
  { name: '$96 droplet', cpu: 8, memory: '16 GB', clients: 700_000, clientsBasis: 'estimate', deliveries: 400_000, deliveriesBasis: 'estimate', saturation: 900_000 },
]

/** The smallest size that holds `clients` delivering `deliveries` a second, if one does. */
export function fit(clients: number, deliveries: number): Size | undefined {
  return SIZES.find((s) => s.clients >= clients && s.deliveries >= deliveries)
}
