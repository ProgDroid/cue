/** What the app asks of the browser window, in one place so tests can stand in for it. */

/** Start over at the same address. Nothing of the person before stays in memory. */
export function reloadPage(): void {
  window.location.reload()
}

const THIS_COMPUTER = ['localhost', '127.0.0.1', '[::1]']

/** Whether somebody else on the network could read what is typed here. */
export function isUnencrypted(at: Pick<Location, 'protocol' | 'hostname'> = window.location): boolean {
  return at.protocol === 'http:' && !THIS_COMPUTER.includes(at.hostname)
}
