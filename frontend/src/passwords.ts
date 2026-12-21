/** What is wrong with a password chosen twice, or '' when nothing is. The server checks
 *  the length too, counting characters the same way. */
export function passwordProblem(password: string, again: string): string {
  const length = [...password].length
  if (length < 10 || length > 200) return 'A password needs 10 to 200 characters.'
  if (password !== again) return 'The two passwords are not the same.'
  return ''
}
