import { describe, it, expect } from 'vitest'
import { BridgeCommand } from '../src/bridge'

const ROUTER = 'ws://localhost:7330'

describe('BridgeCommand', () => {
  describe('CLI command', () => {
    it('runs clasp bridge with the protocol and router', () => {
      expect(new BridgeCommand('osc', ROUTER).command).toBe(
        'clasp bridge -b osc -r ws://localhost:7330'
      )
    })

    it('turns a port into a listen address', () => {
      expect(new BridgeCommand('osc', ROUTER, { port: 8000 }).command).toBe(
        'clasp bridge -b osc -a 0.0.0.0:8000 -r ws://localhost:7330'
      )
      expect(new BridgeCommand('http', ROUTER, { port: 8081 }).command).toContain('-a 0.0.0.0:8081')
    })

    it('MQTT takes the broker and topics', () => {
      const cmd = new BridgeCommand('mqtt', ROUTER, {
        broker: 'mqtt://broker.local:1883',
        topics: ['sensors/#', 'actuators/#'],
      }).command
      expect(cmd).toBe(
        `clasp bridge -b mqtt -a broker.local:1883 -o 'topics=["sensors/#","actuators/#"]' -r ws://localhost:7330`
      )
    })

    it('DMX takes the serial port and universe', () => {
      const cmd = new BridgeCommand('dmx', ROUTER, {
        serial: '/dev/ttyUSB0',
        universe: 1,
        extra: { interface: 'enttec-pro' },
      }).command
      expect(cmd).toBe(
        'clasp bridge -b dmx -a /dev/ttyUSB0 -o universe=1 -o interface=enttec-pro -r ws://localhost:7330'
      )
    })

    it('sACN takes the universe as a list', () => {
      expect(new BridgeCommand('sacn', ROUTER, { universe: 3, port: 5568 }).command).toBe(
        `clasp bridge -b sacn -o 'universes=[3]' -r ws://localhost:7330`
      )
    })

    it('Art-Net takes an output and a universe', () => {
      expect(new BridgeCommand('artnet', ROUTER, { output: '10.0.0.5:6454', universe: 0 }).command).toBe(
        'clasp bridge -b artnet --output 10.0.0.5:6454 -o universe=0 -r ws://localhost:7330'
      )
    })

    it('quotes values with spaces', () => {
      expect(new BridgeCommand('midi', ROUTER, { addr: "Bob's Keys" }).command).toContain(
        `-a 'Bob'\\''s Keys'`
      )
    })

    it('passes the token and ignores unsupported options', () => {
      const cmd = new BridgeCommand('osc', ROUTER, {
        token: 'cpsk_abc',
        namespace: '/stage',
        reconnect: true,
        subnet: 1,
      }).command
      expect(cmd).toBe('clasp bridge -b osc -r ws://localhost:7330 --token cpsk_abc')
    })

    it('keeps an mqtts:// broker so TLS is not dropped', () => {
      expect(new BridgeCommand('mqtt', ROUTER, { broker: 'mqtts://b:8883' }).addr).toBe(
        'mqtts://b:8883'
      )
      expect(new BridgeCommand('mqtt', ROUTER, { broker: 'mqtt://b:1883' }).addr).toBe('b:1883')
    })
  })

  describe('environment', () => {
    it('gives the variables clasp bridge reads', () => {
      const env = new BridgeCommand('mqtt', ROUTER, {
        broker: 'broker:1883',
        topics: ['a/#'],
        token: 'cpsk_x',
      }).toEnv()
      expect(env.split('\n')).toEqual([
        'CLASP_BRIDGE_PROTOCOL=mqtt',
        'CLASP_ROUTER=ws://localhost:7330',
        'CLASP_BRIDGE_ADDR=broker:1883',
        `CLASP_BRIDGE_OPTIONS='{"topics":["a/#"]}'`,
        'CLASP_TOKEN=cpsk_x',
      ])
    })

    it('omits what is not set', () => {
      expect(new BridgeCommand('midi', ROUTER).env).toEqual({
        CLASP_BRIDGE_PROTOCOL: 'midi',
        CLASP_ROUTER: ROUTER,
      })
    })
  })

  describe('Docker Compose', () => {
    it('runs clasp bridge configured by environment', () => {
      const compose = new BridgeCommand('osc', ROUTER, { port: 9001, token: 't' }).toDockerCompose()
      expect(compose).toContain('  bridge-osc:')
      expect(compose).toContain('    image: clasp-cli')
      expect(compose).toContain('    command: ["clasp", "bridge"]')
      expect(compose).toContain('"9001:9001/udp"')
      expect(compose).toContain('CLASP_BRIDGE_ADDR: "0.0.0.0:9001"')
      expect(compose).toContain('CLASP_TOKEN: "t"')
    })

    it('publishes TCP ports for TCP protocols and none for outbound ones', () => {
      expect(new BridgeCommand('http', ROUTER).toDockerCompose()).toContain('"3000:3000/tcp"')
      expect(new BridgeCommand('mqtt', ROUTER).toDockerCompose()).not.toContain('ports:')
      expect(new BridgeCommand('midi', ROUTER).toDockerCompose()).not.toContain('ports:')
      // A port option on a bridge that connects out publishes nothing.
      expect(new BridgeCommand('mqtt', ROUTER, { port: 1883 }).toDockerCompose()).not.toContain(
        'ports:'
      )
    })

    it('listens on every interface inside the container', () => {
      const compose = new BridgeCommand('websocket', ROUTER).toDockerCompose()
      expect(compose).toContain('"8080:8080/tcp"')
      expect(compose).toContain('CLASP_BRIDGE_ADDR: "0.0.0.0:8080"')
      expect(new BridgeCommand('websocket', ROUTER).env.CLASP_BRIDGE_ADDR).toBeUndefined()
    })

    it('takes the image', () => {
      expect(new BridgeCommand('osc', ROUTER, { image: 'me/clasp:4' }).toDockerCompose()).toContain(
        'image: me/clasp:4'
      )
    })
  })
})
