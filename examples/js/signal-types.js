/**
 * CLASP Signal Types Example
 *
 * Demonstrates all five signal types in CLASP:
 * - Param: Stateful values that persist and sync
 * - Event: One-shot triggers that don't persist
 * - Stream: High-frequency data (lossy, fast)
 * - Gesture: Phased input (start/move/end)
 * - Timeline: Automation lanes with keyframes
 *
 * Every signal type is received through the same call, `on(pattern, callback)`.
 * The callback does not say which type arrived, so this example keeps each
 * type under its own address prefix (/mixer, /cue, /sensor, /input,
 * /automation) and subscribes to each prefix on its own.
 *
 * A router does not send a client its own events, streams, gestures or
 * timelines, so a second client (the listener) receives those. Params are
 * different: a client that subscribes to a param gets its own changes back.
 *
 * Usage:
 *   node signal-types.js
 */

import { Clasp, timelineFrom } from '@clasp-to/core';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  console.log('=== CLASP Signal Types Example ===\n');

  const client = new Clasp(CLASP_URL, { name: 'Signal Types Demo' });
  await client.connect();
  console.log('Connected to CLASP server');

  const listener = new Clasp(CLASP_URL, { name: 'Signal Types Listener' });
  await listener.connect();
  console.log('Listener connected (receives what the first client sends)');

  // =====================
  // 1. PARAM - Stateful Values
  // =====================
  console.log('\n--- 1. PARAM (Stateful Values) ---');
  console.log('Params persist on the server and sync to late joiners.\n');

  // Subscribe to params
  client.on('/mixer/**', (value, address) => {
    console.log(`[PARAM] ${address} = ${JSON.stringify(value)}`);
  });

  await sleep(100);

  // Set some param values (set() sends and returns at once, no await needed)
  client.set('/mixer/master/volume', 0.8);
  client.set('/mixer/master/mute', false);
  client.set('/mixer/channel/1/volume', 0.65);
  client.set('/mixer/channel/1/pan', 0.0);
  client.set('/mixer/channel/1/eq', { low: 0, mid: 2, high: -1 });

  await sleep(300);

  // Last value received (sync). It is filled by the subscription above, so it
  // is current for addresses that subscription matches.
  const masterVol = client.cached('/mixer/master/volume');
  console.log(`\nCached master volume: ${masterVol}`);

  // Get current value (async). The listener has no subscription on /mixer, so
  // this asks the router; get() resolves to the value itself.
  const channel1 = await listener.get('/mixer/channel/1/volume');
  console.log(`Fetched channel 1 volume: ${channel1}`);

  // =====================
  // 2. EVENT - One-Shot Triggers
  // =====================
  console.log('\n--- 2. EVENT (One-Shot Triggers) ---');
  console.log('Events fire once and are not stored. Miss it and it\'s gone.\n');

  // Subscribe to events
  listener.on('/cue/**', (payload, address) => {
    console.log(`[EVENT] ${address}:`, payload);
  });

  listener.on('/button/**', (payload, address) => {
    console.log(`[EVENT] ${address} pressed`);
  });

  await sleep(100);

  // Emit events
  client.emit('/cue/go', { cueId: 'intro', fadeTime: 2.0 });
  client.emit('/cue/stop', { immediate: false });
  client.emit('/button/play');
  client.emit('/button/record', { armed: true });

  // Events with a structured payload
  client.emit('/notification/alert', {
    title: 'Warning',
    message: 'CPU usage high',
    level: 'warning'
  });

  await sleep(300);

  // =====================
  // 3. STREAM - High-Frequency Data
  // =====================
  console.log('\n--- 3. STREAM (High-Frequency Data) ---');
  console.log('Streams are lossy but fast. Use for sensors, meters, etc.\n');

  let streamCount = 0;

  // Subscribe to streams with rate limiting
  listener.on('/sensor/**', (value, address) => {
    streamCount++;
    if (streamCount % 10 === 0) {
      console.log(`[STREAM] ${address} = ${JSON.stringify(value)} (received ${streamCount} total)`);
    }
  }, { maxRate: 30 }); // Limit to 30 updates/sec

  await sleep(100);

  // Stream sensor data at 60Hz for 1 second
  console.log('Streaming 60 values...');
  for (let i = 0; i < 60; i++) {
    const t = i / 60;
    client.stream('/sensor/accelerometer', {
      x: Math.sin(t * Math.PI * 2),
      y: Math.cos(t * Math.PI * 2),
      z: 0.98 + Math.random() * 0.02
    });

    client.stream('/sensor/temperature', 22.5 + Math.random() * 0.5);

    await sleep(16);
  }

  await sleep(300);

  console.log(`Sent 120 stream values, received ${streamCount} (rate limited)`);

  // =====================
  // 4. GESTURE - Phased Input
  // =====================
  console.log('\n--- 4. GESTURE (Phased Input) ---');
  console.log('Gestures have start/move/end phases. Used for touch, pen, drag.\n');

  // Subscribe to gestures. The callback gets the gesture data you sent plus
  // the phase and the gesture id (as gestureId).
  listener.on('/input/**', (gesture) => {
    const { gestureId, phase, x, y } = gesture;
    console.log(`[GESTURE] ${phase.toUpperCase()} id=${gestureId} at (${x?.toFixed(0)}, ${y?.toFixed(0)})`);
  });

  await sleep(100);

  // Simulate a drag gesture. The id is a number that ties the phases together.
  const gestureId = 1;

  client.gesture('/input/mouse', gestureId, 'start', { x: 100, y: 100 });

  for (let i = 1; i <= 5; i++) {
    client.gesture('/input/mouse', gestureId, 'move', {
      x: 100 + i * 20,
      y: 100 + i * 10
    });
    await sleep(50);
  }

  client.gesture('/input/mouse', gestureId, 'end', { x: 200, y: 150 });

  await sleep(300);

  // =====================
  // 5. TIMELINE - Automation
  // =====================
  console.log('\n--- 5. TIMELINE (Automation Lanes) ---');
  console.log('Timelines carry keyframes for automated playback.\n');

  // Subscribe to timelines. A timeline arrives as a map value; the router
  // does not play it, the subscriber does.
  listener.on('/automation/**', (value, address) => {
    const timeline = timelineFrom(value);
    if (timeline) {
      const last = timeline.keyframes[timeline.keyframes.length - 1];
      console.log(
        `[TIMELINE] ${address}: ${timeline.keyframes.length} keyframes over ` +
          `${last.time} us, loop=${timeline.loop}`
      );
    } else {
      console.log(`[TIMELINE] ${address}: ${JSON.stringify(value)}`);
    }
  });

  await sleep(100);

  // Keyframe times are microseconds from the start of the timeline, so
  // 1_000_000 is one second. The last keyframe ends the timeline: 5 seconds here.
  client.timeline('/automation/light/brightness', [
    { time: 0, value: 0.0, easing: 'linear' },
    { time: 1_000_000, value: 1.0, easing: 'ease-out' },
    { time: 3_000_000, value: 1.0, easing: 'linear' },
    { time: 4_000_000, value: 0.3, easing: 'ease-in-out' },
    { time: 5_000_000, value: 0.0, easing: 'linear' }
  ], { loop: true });

  // A color timeline that starts one second from now (server time, in
  // microseconds)
  client.timeline('/automation/light/color', [
    { time: 0, value: { r: 255, g: 0, b: 0 }, easing: 'linear' },
    { time: 2_500_000, value: { r: 0, g: 255, b: 0 }, easing: 'linear' },
    { time: 5_000_000, value: { r: 255, g: 0, b: 0 }, easing: 'linear' }
  ], { loop: true, startTime: client.time() + 1_000_000 });

  // The client can send a timeline but has no call to read one back.

  await sleep(500);

  // =====================
  // Summary
  // =====================
  console.log('\n=== Signal Type Summary (protocol defaults) ===');
  console.log('| Type     | QoS     | Persists | Use Case                    |');
  console.log('|----------|---------|----------|-----------------------------|');
  console.log('| Param    | Confirm | Yes      | Faders, settings, state     |');
  console.log('| Event    | Confirm | No       | Button press, cue trigger   |');
  console.log('| Stream   | Fire    | No       | Sensors, meters (30-60Hz)   |');
  console.log('| Gesture  | Fire    | No       | Touch, pen, mouse drag      |');
  console.log('| Timeline | Commit  | No       | Animation, automation       |');

  client.close();
  listener.close();
  console.log('\n=== Signal types demo complete ===');
}

main().catch(console.error);
