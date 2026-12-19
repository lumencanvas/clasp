// Starting points for the configurator. Keys are those of DEFAULTS in
// RelayConfigurator.vue.
export const PRESETS = {
  minimal: {
    label: 'Minimal (Dev)',
    description: 'Defaults only, nothing extra',
    config: {}
  },
  chat: {
    label: 'Chat App',
    description: 'Auth, app-config with chat scopes + write rules + visibility, persistence',
    config: {
      authEnabled: true,
      authPort: 7350,
      authDb: 'relay-auth.db',
      tokenTtl: 86400,
      persistEnabled: true,
      persistPath: 'relay-state.json',
      persistInterval: 30,
      appConfigEnabled: true,
      appConfig: {
        scopes: [
          { action: 'read', pattern: '/chat/user/{userId}/**' },
          { action: 'write', pattern: '/chat/user/{userId}/**' },
          { action: 'write', pattern: '/chat/room/*/messages/**' },
          { action: 'read', pattern: '/chat/room/**' },
          { action: 'read', pattern: '/chat/registry/**' }
        ],
        writeRules: [
          {
            path: '/chat/user/{userId}/**',
            mode: 'all',
            allowNullWrite: false,
            preChecks: [],
            checks: [{ type: 'segment_equals_session', segment: 'userId' }]
          },
          {
            path: '/chat/room/{roomId}/messages/{msgId}',
            mode: 'all',
            allowNullWrite: false,
            preChecks: [],
            checks: [
              { type: 'value_field_equals_session', field: 'userId' },
              { type: 'require_value_field', field: 'timestamp' }
            ]
          }
        ],
        snapshotVisibility: [
          { matchMode: 'path', path: '/chat/user/*/private/**', pathContains: '', visible: 'owner', ownerSegment: 'userId', publicSub: '', lookup: '' },
          { matchMode: 'catchall', path: '', pathContains: '', visible: true, ownerSegment: '', publicSub: '', lookup: '' }
        ],
        snapshotTransforms: [],
        rateLimits: { loginMaxAttempts: 5, loginWindowSecs: 60, registerMaxAttempts: 10, registerWindowSecs: 60 }
      }
    }
  },
  iot: {
    label: 'IoT Sensors',
    description: 'MQTT embedded + HTTP bridge, rules engine, persistence, no auth',
    config: {
      mqttEnabled: true,
      mqttPort: 1883,
      mqttNamespace: '/mqtt',
      httpBridgeEnabled: true,
      httpBridgePort: 8080,
      persistEnabled: true,
      persistPath: 'sensor-state.json',
      persistInterval: 10,
      rulesEnabled: true,
      rulesPath: 'rules.json',
      rules: [
        {
          id: 'rule_1',
          name: 'Temperature Alert',
          trigger: { type: 'on_threshold', address: '/mqtt/sensors/hall/temperature', threshold: 40, direction: 'above' },
          conditions: [],
          actions: [
            { type: 'set', address: '/alerts/temperature', value: 'HIGH' },
            { type: 'publish', address: '/notifications/alert', value: 'Temperature exceeded threshold' }
          ],
          cooldown: 30000
        }
      ]
    }
  },
  lighting: {
    label: 'Lighting Control',
    description: 'OSC embedded + Art-Net, DMX, sACN, MIDI bridges, rules',
    config: {
      oscEnabled: true,
      oscPort: 9000,
      oscNamespace: '/osc',
      artnetEnabled: true,
      dmxEnabled: true,
      dmxSerialPort: '/dev/ttyUSB0',
      sacnEnabled: true,
      sacnUniverses: '1-4',
      midiEnabled: true,
      rulesEnabled: true,
      rulesPath: 'rules.json',
      rules: [
        {
          id: 'rule_1',
          name: 'Master Dimmer Scale',
          trigger: { type: 'on_change', address: '/osc/lights/master' },
          conditions: [],
          actions: [
            { type: 'set_from_trigger', address: '/dmx/0/1', value: '', transform: { type: 'scale', factor: 255, offset: 0 } }
          ],
          cooldown: 0
        }
      ]
    }
  },
  production: {
    label: 'Production',
    description: 'Auth, WSS and QUIC, persistence+journal, health+metrics, HTTP+WS bridges, CORS, drain',
    config: {
      authEnabled: true,
      authPort: 7350,
      authDb: 'relay-auth.db',
      adminTokenPath: '/var/lib/clasp/admin.token',
      tokenTtl: 3600,
      corsOrigin: 'https://app.example.com',
      wsTls: true,
      quicEnabled: true,
      quicPort: 7331,
      certPath: '/etc/certs/relay.crt',
      keyPath: '/etc/certs/relay.key',
      persistEnabled: true,
      persistPath: '/var/lib/clasp/state.json',
      persistInterval: 15,
      journalEnabled: true,
      journalPath: '/var/lib/clasp/journal.db',
      healthEnabled: true,
      healthPort: 8080,
      metricsEnabled: true,
      metricsPort: 9090,
      drainTimeout: 30,
      httpBridgeEnabled: true,
      httpBridgePort: 8081,
      httpBridgeOrigins: 'https://app.example.com',
      wsBridgeEnabled: true,
      wsBridgePort: 9000
    }
  }
}
