// One-time bootstrap, before the first updater-enabled release only.
import { generateKeyPairSync } from 'node:crypto'
import { spawnSync } from 'node:child_process'
import { existsSync, writeFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
const repo = 'oshoubber/Ion'
const pinPath = fileURLToPath(new URL('../assets/update.pub', import.meta.url))
if (existsSync(pinPath)) {
  throw Error('A public key is already pinned. Preserve it and verify the existing signing setup.')
}
function gh(args,input) {
  const r = spawnSync('gh', ['secret',...args,'--repo',repo], {input,encoding:'utf8',windowsHide:true})
  if (r.error || r.status !== 0) throw Error(r.error?.message ?? r.stderr)
  return r.stdout
}
if (JSON.parse(gh(['list','--json','name'])).some(k=>k.name==='ION_UPDATE_KEY')) {
  throw Error('Signing secret already exists. Do not replace a deployed key.')
}
const {privateKey,publicKey}=generateKeyPairSync('ed25519')
const pin=publicKey.export({format:'der',type:'spki'}).subarray(-32)
writeFileSync(pinPath,pin,{flag:'wx'})
gh(['set','ION_UPDATE_KEY'],privateKey.export({format:'der',type:'pkcs8'}).toString('base64'))
if (!JSON.parse(gh(['list','--json','name'])).some(k=>k.name==='ION_UPDATE_KEY')) {
  throw Error('Could not confirm the signing secret. Check GitHub before retrying.')
}
console.log('Configured the Actions secret. Commit assets/update.pub before releasing.')
