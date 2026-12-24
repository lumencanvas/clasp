// Benchmark figures measured on DigitalOcean droplets with
// tools/clasp-bench (CLASP 5.0, December 2026). Each has a results README
// under tools/clasp-bench/results/.

const RESULTS = 'https://github.com/lumencanvas/clasp/tree/main/tools/clasp-bench/results'

// One relay on the $6 droplet (1 shared vCPU, 1 GB), and the 5-relay cluster.
export const serverStats = [
  { value: '25,000', label: 'Idle clients', detail: '$6 droplet, 1 GB: 12.9 KB each in the relay' },
  { value: '49k/s', label: 'Room deliveries', detail: '5,000 clients in rooms of 50, all delivered, p99 38 ms' },
  { value: '100k/s', label: 'Fan-out deliveries', detail: 'One publisher to 1,000 subscribers, all delivered, p99 178 ms' },
  { value: '9.1 s', label: 'Reconnect storm', detail: '10,000 clients dropped at once, all back' },
  { value: '72 h', label: 'Soak', detail: '20,501 clients with traffic, none dropped, memory levels off at 333 MB' },
  { value: '5 relays', label: 'Cluster', detail: 'Over NATS: all delivered, p99 between relays 27 ms' }
]

// The same load against each server, one at a time, on one 2 vCPU / 4 GB
// droplet with each server's defaults (stage V2).
export const versus = {
  headers: ['Server', 'Fan-out 100k/s', 'Rooms 245k/s', 'Fan-in 25k/s', 'Idle client'],
  rows: [
    { server: 'CLASP', values: ['100%, p99 31 ms', '100%, p99 0.56 s', '99.95%, p99 16 ms', '13.6 KB'], best: true },
    { server: 'Centrifugo', values: ['100%, p99 40 ms', '98.9%, p99 5.1 s', '100%, p99 51 ms', '35.7 KB'] },
    { server: 'Mosquitto', values: ['45%', '26%', '100%, p99 13 ms', '1.0 KB'] },
    { server: 'NanoMQ', values: ['58%', '9%', '59%', '13.0 KB'] },
    { server: 'EMQX', values: ['26%', '4%', '0%', '36.9 KB'] }
  ],
  link: `${RESULTS}/2026-12-18-v2`
}

export const resultsLink = RESULTS
