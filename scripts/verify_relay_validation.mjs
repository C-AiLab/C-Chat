// Sanity-check the frontend relay URL validation logic (mirrors
// SettingsModal.tsx validateRelayUrl) against the user-specified inputs.
const validateRelayUrl = (addr) => {
  try {
    const u = new URL(addr);
    if (u.protocol !== 'https:' && u.protocol !== 'http:') return false;
    if (!u.hostname) return false;
    return true;
  } catch {
    return false;
  }
};

const cases = [
  ['https://relay.example.com', true],   // valid
  ['https://relay.yourdomain.com', true],
  ['http://relay.lan:3340', true],       // http allowed (self-host)
  ['https://localhost:9999', true],      // valid but unreachable (task 3)
  ['随便乱写', false],                    // garbage
  ['not a url', false],
  ['https://', false],                   // empty host
  ['http://', false],
  ['', false],                           // empty
  ['ftp://example.com', false],          // dangerous protocol
  ['javascript:alert(1)', false],        // dangerous protocol
  ['file:///etc/passwd', false],
  ['ws://relay.example.com', false],
];

let fail = 0;
for (const [input, expected] of cases) {
  const got = validateRelayUrl(input);
  const mark = got === expected ? 'PASS' : 'FAIL';
  if (got !== expected) fail++;
  console.log(`${mark}  ${JSON.stringify(input)} -> ${got} (expected ${expected})`);
}
console.log(fail === 0 ? `\nAll ${cases.length} cases behave as specified.` : `\n${fail} case(s) FAILED`);
process.exit(fail === 0 ? 0 : 1);
