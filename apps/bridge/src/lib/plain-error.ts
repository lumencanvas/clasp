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

/** Why a Studio elsewhere did not let this app join, in words. */
export function joinProblem(message: string, sentCode: boolean): string {
  const m = message.toLowerCase()
  if (/auth|unauthori[sz]ed|forbidden|\b40[13]\b|token/.test(m)) {
    return sentCode
      ? 'It did not take the code: check it with whoever runs that Studio.'
      : 'It asks for a code: put the code in Code.'
  }
  if (/refused|unreachable|enotfound|getaddrinfo/.test(m)) {
    return 'Nothing answers at that address: check it, and that the other Studio is running.'
  }
  if (/timed? ?out/.test(m)) {
    return 'No answer in time: check the address, and that both computers are on the same network.'
  }
  return message
}
