// What a device's problem means and what to do about it, in plain words.
// The engine's own message stays available for the curious and for Pro.

export interface Problem {
  /** One short line for the card. */
  title: string
  /** What to try. */
  hint: string
}

export function problemOf(protocol: string, error: string): Problem {
  const e = error.toLowerCase()
  const port = error.match(/:(\d{2,5})\b/)?.[1]
  if (e.includes('address already in use') || e.includes('eaddrinuse')) {
    return {
      title: port ? `Port ${port} is taken` : 'Its port is taken',
      hint: 'Another app, or another device here, already listens on it. Pick a different port in its settings, or quit the other app.',
    }
  }
  if (protocol === 'mqtt' && (e.includes('broker') || e.includes('refused'))) {
    return {
      title: 'No MQTT broker answers',
      hint: 'A broker such as Mosquitto or the one in Home Assistant has to run somewhere. Put its address in the settings.',
    }
  }
  if (e.includes('refused') || e.includes('econnrefused')) {
    return { title: 'Nothing answers there', hint: 'Check that the other side is running and the address and port are right.' }
  }
  if (e.includes('timed out') || e.includes('timeout')) {
    return { title: 'No answer in time', hint: 'Check the address, and that both computers are on the same network.' }
  }
  if (e.includes('permission') || e.includes('access denied') || e.includes('eacces')) {
    return { title: 'Not allowed', hint: 'Ports below 1024 need extra rights; use a higher one. On macOS, allow the Bridge in Privacy settings if asked.' }
  }
  if (protocol === 'midi' && (e.includes('port') || e.includes('not found'))) {
    return { title: 'That MIDI port is gone', hint: 'Plug the device in again, or pick its port again in the settings.' }
  }
  if (protocol === 'dmx' && (e.includes('serial') || e.includes('not found') || e.includes('no such'))) {
    return { title: 'The DMX interface is not found', hint: 'Plug it in, then pick it again in the settings.' }
  }
  return { title: 'It stopped working', hint: 'Open its settings to check them, or restart it.' }
}
