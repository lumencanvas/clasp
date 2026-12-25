/**
 * The words of an error from the main process, without what Electron puts
 * in front of them ("Error invoking remote method 'start-server': Error: ").
 */
export function plainError(message: string | undefined): string {
  return (message || '')
    .replace(/^Error invoking remote method '[^']*':\s*/, '')
    .replace(/^(?:[A-Za-z]*Error:\s*)+/, '')
    .trim()
}
