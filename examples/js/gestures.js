/**
 * CLASP Gestures Example
 *
 * Demonstrates gesture handling for touch, pen, and mouse input:
 * - Gesture lifecycle (start -> move -> end)
 * - Multi-touch support
 * - Gesture coalescing (bandwidth reduction)
 * - Gesture metadata (pressure, tilt, etc.)
 *
 * A gesture is sent with gesture(address, id, phase, data). The id is a
 * number that ties the phases of one touch together; give each finger its
 * own. Subscribers receive the data you sent plus `phase` and `gestureId`.
 *
 * The router does not send a client its own gestures, which is why this
 * example uses two clients: one publishes, one subscribes.
 *
 * Usage:
 *   node gestures.js
 */

import { Clasp } from '@clasp-to/core';

const CLASP_URL = process.env.CLASP_URL || 'ws://localhost:7330';

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  console.log('=== CLASP Gestures Example ===\n');

  // Create publisher (simulates touch input device)
  const publisher = new Clasp(CLASP_URL, { name: 'Touch Input' });
  await publisher.connect();
  console.log('Publisher connected');

  // Create subscriber (receives gestures)
  const subscriber = new Clasp(CLASP_URL, { name: 'Gesture Viewer' });
  await subscriber.connect();
  console.log('Subscriber connected');

  // Track gestures in progress, and how many moves each one delivered
  const activeGestures = new Map();
  const movesReceived = new Map();

  // Subscribe to gesture updates
  subscriber.on('/touch/**', (gesture) => {
    const { gestureId: id, phase, x, y, pressure, metadata } = gesture;

    switch (phase) {
      case 'start':
        activeGestures.set(id, { startX: x, startY: y, moves: 0 });
        console.log(`[GESTURE START] id=${id} at (${x.toFixed(1)}, ${y.toFixed(1)})`);
        if (metadata) {
          console.log(`                metadata: ${JSON.stringify(metadata)}`);
        }
        break;

      case 'move': {
        const g = activeGestures.get(id);
        if (g) {
          g.moves++;
          g.lastX = x;
          g.lastY = y;
          // Only log every 10th move to reduce spam
          if (g.moves % 10 === 0) {
            console.log(`[GESTURE MOVE] id=${id} at (${x.toFixed(1)}, ${y.toFixed(1)}) pressure=${(pressure || 1).toFixed(2)} moves=${g.moves}`);
          }
        }
        break;
      }

      case 'end': {
        const ended = activeGestures.get(id);
        if (ended) {
          const dx = (ended.lastX || x) - ended.startX;
          const dy = (ended.lastY || y) - ended.startY;
          const distance = Math.sqrt(dx * dx + dy * dy);
          console.log(`[GESTURE END] id=${id} total_moves=${ended.moves} distance=${distance.toFixed(1)}px`);
          movesReceived.set(id, ended.moves);
          activeGestures.delete(id);
        }
        break;
      }

      case 'cancel':
        console.log(`[GESTURE CANCEL] id=${id}`);
        activeGestures.delete(id);
        break;
    }
  });

  await sleep(100);

  // =====================
  // 1. Simple Touch Gesture
  // =====================
  console.log('\n--- 1. Simple Touch Gesture ---');

  const gestureId1 = 1;

  // Start
  publisher.gesture('/touch/finger/1', gestureId1, 'start', { x: 100, y: 100 });

  // Simulate 60Hz movement for 1 second
  for (let i = 0; i < 60; i++) {
    publisher.gesture('/touch/finger/1', gestureId1, 'move', {
      x: 100 + i * 3,
      y: 100 + Math.sin(i * 0.2) * 50
    });
    await sleep(16); // ~60fps
  }

  // End
  publisher.gesture('/touch/finger/1', gestureId1, 'end', { x: 280, y: 100 });

  await sleep(200);

  // =====================
  // 2. Pressure-Sensitive Pen
  // =====================
  console.log('\n--- 2. Pressure-Sensitive Pen ---');

  const penId = 2;

  publisher.gesture('/touch/pen', penId, 'start', {
    x: 50,
    y: 50,
    pressure: 0.1,
    tiltX: 0,
    tiltY: 45
  });

  // Draw a stroke with varying pressure
  for (let i = 0; i < 30; i++) {
    const t = i / 30;
    publisher.gesture('/touch/pen', penId, 'move', {
      x: 50 + i * 10,
      y: 50 + Math.sin(t * Math.PI) * 30,
      pressure: 0.1 + Math.sin(t * Math.PI) * 0.7, // 0.1 -> 0.8 -> 0.1
      tiltX: t * 20 - 10,
      tiltY: 45
    });
    await sleep(33); // ~30fps
  }

  publisher.gesture('/touch/pen', penId, 'end', { x: 350, y: 50, pressure: 0 });

  await sleep(200);

  // =====================
  // 3. Multi-Touch (Pinch Zoom)
  // =====================
  console.log('\n--- 3. Multi-Touch (Pinch Zoom) ---');

  // Each finger has its own gesture id
  const finger1 = 3;
  const finger2 = 4;

  // Start both fingers
  publisher.gesture('/touch/finger/1', finger1, 'start', { x: 200, y: 200 });
  publisher.gesture('/touch/finger/2', finger2, 'start', { x: 220, y: 200 });

  // Pinch out (spread fingers apart)
  for (let i = 0; i < 20; i++) {
    const spread = i * 5;

    publisher.gesture('/touch/finger/1', finger1, 'move', { x: 200 - spread, y: 200 });
    publisher.gesture('/touch/finger/2', finger2, 'move', { x: 220 + spread, y: 200 });

    await sleep(50);
  }

  // End both fingers
  publisher.gesture('/touch/finger/1', finger1, 'end', { x: 100, y: 200 });
  publisher.gesture('/touch/finger/2', finger2, 'end', { x: 320, y: 200 });

  await sleep(200);

  // =====================
  // 4. High-Frequency Input (Demonstrates Coalescing)
  // =====================
  console.log('\n--- 4. High-Frequency Input (240Hz Pen) ---');
  console.log('Sending 240 gesture moves (a router may coalesce them, so expect fewer received)...');

  const hfId = 5;
  let sentCount = 0;

  publisher.gesture('/touch/highfreq', hfId, 'start', { x: 0, y: 0 });

  // Simulate 240Hz pen input for 1 second
  const startTime = Date.now();
  for (let i = 0; i < 240; i++) {
    publisher.gesture('/touch/highfreq', hfId, 'move', {
      x: i,
      y: Math.sin(i * 0.1) * 50
    });
    sentCount++;

    // Simulate ~240Hz
    const elapsed = Date.now() - startTime;
    const expected = (i + 1) * (1000 / 240);
    if (expected > elapsed) {
      await sleep(expected - elapsed);
    }
  }

  publisher.gesture('/touch/highfreq', hfId, 'end', { x: 240, y: 0 });

  console.log(`Sent ${sentCount} moves`);
  await sleep(500);

  // Check coalescing stats (the gesture has ended, so read the saved count)
  const received = movesReceived.get(hfId);
  if (received !== undefined) {
    const reduction = ((sentCount - received) / sentCount * 100).toFixed(1);
    console.log(`Received ${received} moves (${reduction}% bandwidth reduction)`);
  }

  // =====================
  // 5. Gesture with Metadata
  // =====================
  console.log('\n--- 5. Gesture with Custom Metadata ---');

  const metaId = 6;

  // Any extra fields in the data come through to the subscriber as they are
  const brush = {
    device: 'wacom-intuos',
    tool: 'brush',
    size: 24,
    color: '#ff5500'
  };

  publisher.gesture('/touch/custom', metaId, 'start', { x: 100, y: 100, metadata: brush });
  publisher.gesture('/touch/custom', metaId, 'move', { x: 150, y: 120, metadata: brush });
  publisher.gesture('/touch/custom', metaId, 'end', { x: 200, y: 140 });

  await sleep(300);

  publisher.close();
  subscriber.close();
  console.log('\n=== Gesture demos complete ===');
}

main().catch(console.error);
