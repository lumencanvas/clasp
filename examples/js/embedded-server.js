/**
 * Example: a Node.js application with CLASP integration
 *
 * Publishes data from your business logic and takes commands from other
 * clients. To start a relay from the same program, see relay-server.js.
 *
 * Usage:
 *   npm install @clasp-to/core
 *   node embedded-server.js
 */

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

const { ClaspBuilder } = require('@clasp-to/core');

async function main() {
  console.log('╔══════════════════════════════════════════════════════════╗');
  console.log('║      Node.js Application with CLASP Integration          ║');
  console.log('╚══════════════════════════════════════════════════════════╝');

  // Connect to CLASP router
  const clasp = await new ClaspBuilder(CLASP_URL)
    .name('Node.js Sensor Hub')
    .connect();

  console.log('Connected to CLASP router');

  // Subscribe to commands from other clients
  clasp.on('/commands/**', (value, address) => {
    console.log(`Received command: ${address} = ${JSON.stringify(value)}`);

    // Handle commands
    if (address === '/commands/reset') {
      console.log('Resetting sensors...');
      // Your reset logic here
    }
  });

  // Publish sensor data periodically
  setInterval(() => {
    const cpuUsage = Math.random() * 0.6 + 0.2; // 20-80%
    const memoryUsage = Math.random() * 0.3 + 0.4; // 40-70%
    const temperature = Math.random() * 15 + 20; // 20-35°C
    const uptime = process.uptime();

    clasp.set('/system/cpu', cpuUsage);
    clasp.set('/system/memory', memoryUsage);
    clasp.set('/sensors/temperature', temperature);
    clasp.set('/system/uptime', Math.floor(uptime));

    console.log(
      `Published: cpu=${(cpuUsage * 100).toFixed(1)}%, ` +
      `mem=${(memoryUsage * 100).toFixed(1)}%, ` +
      `temp=${temperature.toFixed(1)}°C`
    );
  }, 1000);

  // Handle shutdown
  process.on('SIGINT', () => {
    console.log('\nShutting down...');
    clasp.close();
    process.exit(0);
  });

  console.log('\nPublishing sensor data every second...');
  console.log('Press Ctrl+C to stop\n');
}

main().catch(console.error);
