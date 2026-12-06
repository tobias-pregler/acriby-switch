# Creates the release signing key, once, on your own PC:
#   powershell -ExecutionPolicy Bypass -File scripts\new-release-key.ps1
#
# Writes the private key, encrypted with a password, to -KeyFile (outside the repository), saves the
# password beside it as `<key>.dpapi` (encrypted by Windows for this account, so releases don't ask
# for it) and prints the public key to put in RELEASE_KEYS in src\update.rs. Without -Password a
# random 32-byte password is made.
#
# File format, as scripts\release.ps1 reads it:
#   "WBK1" | salt (16) | IV (16) | HMAC-SHA256 (32) | AES-256-CBC ciphertext
# with the AES and HMAC keys derived from the password by PBKDF2-SHA256 (600,000 rounds).
#
# Back up the key file and its password (scripts\new-release-key.ps1 -ShowPassword prints it). Without
# them no further update can be installed automatically.
param(
    [string]$KeyFile = (Join-Path $env:USERPROFILE '.acriby\release-key.wbk'),
    [Security.SecureString]$Password,
    [switch]$ShowPassword
)
$ErrorActionPreference = 'Stop'

function ConvertTo-PlainText([Security.SecureString]$Secure) {
    $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($Secure)
    try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr) }
}

if ($ShowPassword) {
    $saved = "$KeyFile.dpapi"
    if (-not (Test-Path -LiteralPath $saved -PathType Leaf)) { throw "No saved password at $saved." }
    ConvertTo-PlainText (ConvertTo-SecureString ([IO.File]::ReadAllText($saved).Trim()))
    return
}

if (Test-Path -LiteralPath $KeyFile) { throw "$KeyFile already exists. Refusing to overwrite a release key." }
$repo = Split-Path $PSScriptRoot -Parent
if ([IO.Path]::GetFullPath($KeyFile).StartsWith([IO.Path]::GetFullPath($repo), [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Keep the key file outside the repository, so it can never be committed.'
}
$rng = [Security.Cryptography.RandomNumberGenerator]::Create()
if (-not $Password) {
    $bytes = New-Object byte[] 32
    $rng.GetBytes($bytes)
    $Password = ConvertTo-SecureString ([Convert]::ToBase64String($bytes)) -AsPlainText -Force
    [Array]::Clear($bytes, 0, $bytes.Length)
}
if ((ConvertTo-PlainText $Password).Length -lt 12) { throw 'Use a password of at least 12 characters.' }

# A new P-256 key that lives only in this process, then its private and public blobs.
$params = New-Object Security.Cryptography.CngKeyCreationParameters
$params.ExportPolicy = [Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
# [NullString]: a plain $null would become "" and save a named key in the Windows key store.
$key = [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::ECDsaP256, [NullString]::Value, $params)
$private = $key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob)
$public = [Convert]::ToBase64String($key.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob))

# Check the pair signs and verifies before anything is written.
$probe = [Text.Encoding]::ASCII.GetBytes('Acriby Switch release key check')
$signer = New-Object Security.Cryptography.ECDsaCng($key)
$signer.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
$sig = $signer.SignData($probe)
$signer.Dispose(); $key.Dispose()
$pub = [Security.Cryptography.CngKey]::Import([Convert]::FromBase64String($public), [Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob)
$verifier = New-Object Security.Cryptography.ECDsaCng($pub)
$verifier.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
$ok = $verifier.VerifyData($probe, $sig)
$verifier.Dispose(); $pub.Dispose()
if (-not $ok) { throw 'The new key failed its own signature check. Nothing was written.' }

# Encrypt: PBKDF2 -> AES key | HMAC key; MAC over "WBK1" | salt | IV | ciphertext.
$salt = New-Object byte[] 16; $rng.GetBytes($salt)
$iv = New-Object byte[] 16; $rng.GetBytes($iv)
$rng.Dispose()
$kdf = New-Object Security.Cryptography.Rfc2898DeriveBytes((ConvertTo-PlainText $Password), $salt, 600000,
    [Security.Cryptography.HashAlgorithmName]::SHA256)
try { $keys = $kdf.GetBytes(64) } finally { $kdf.Dispose() }
$aes = [Security.Cryptography.Aes]::Create()
$aes.Key = [byte[]]$keys[0..31]; $aes.IV = $iv
try { $cipher = $aes.CreateEncryptor().TransformFinalBlock($private, 0, $private.Length) } finally { $aes.Dispose() }
[Array]::Clear($private, 0, $private.Length)
$magic = [Text.Encoding]::ASCII.GetBytes('WBK1')
$hmac = New-Object Security.Cryptography.HMACSHA256(, [byte[]]$keys[32..63])
$mac = $hmac.ComputeHash([byte[]]($magic + $salt + $iv + $cipher))
$hmac.Dispose(); [Array]::Clear($keys, 0, $keys.Length)

New-Item -ItemType Directory -Force (Split-Path $KeyFile -Parent) | Out-Null
[IO.File]::WriteAllBytes($KeyFile, [byte[]]($magic + $salt + $iv + $mac + $cipher))
[IO.File]::WriteAllText("$KeyFile.dpapi", (ConvertFrom-SecureString $Password), (New-Object Text.UTF8Encoding($false)))

Write-Host "Private key: $KeyFile (encrypted; password saved beside it for this Windows account)"
Write-Host "Public key:  $public"
Write-Host 'Put the public key in RELEASE_KEYS in src\update.rs.'
Write-Host 'Back up the key file and its password (-ShowPassword prints it) somewhere safe, such as a password manager.'
