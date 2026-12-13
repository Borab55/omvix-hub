# Omvix Hub — Windows Kod İmzalama (Authenticode) ve Pipeline Rehberi

Bu belge, **Omvix Hub** ikilileri (`omvix-hub.exe`, `omvix-cli.exe`), kurulum dosyası (`OmvixHub-vX.Y.Z-Setup.exe`) ve yerleşik **İmzalı Güncelleyici** (`PINNED_SIGNER_SUBJECT` + `AuthenticodeValid` politikası) için Authenticode sertifika seçeneklerini, GitHub Actions CI/CD kurulum adımlarını ve yayıncı sabitleme sürecini açıklar.

---

## 1. Sağlayıcı Seçeneklerinin Karşılaştırması

| Sağlayıcı / Yöntem | Maliyet | Bireysel / OSS Uygunluğu | Anahtar Depolama | Yayıncı Adı (`Subject`) | Notlar |
|---|---|---|---|---|---|
| **SignPath.io (SignPath Foundation)** *(OSS Planı)* | **Ücretsiz** | Evet (`MIT OR Apache-2.0` açık kaynak proje) | SignPath Bulut HSM | `SignPath Foundation` *(veya atanan OSS sertifikası)* | Herkese açık GitHub deposu ve sürüm geçmişi gerekir; CI'da tam otomatik (`signpath/github-action-submit-signing-request@v3`). |
| **Azure Trusted Signing (Microsoft Artifact Signing)** | **\$9.99 / ay** *(5.000 imza/ay)* | Desteklenen ülke/kurum kimlik doğrulaması | Azure Bulut HSM | Doğrulanmış ad / şirket | OIDC federated identity ile şifresiz/secret'sız Azure OAuth (`azure/login@v2` + `azure/artifact-signing-action@v2`). |
| **Certum Open Source** *(SimplySign Bulut HSM)* | **~€49 – \$58 / yıl** | Evet (dünya geneli bireysel OSS) | Bulut HSM (SimplySign) | `Open Source Developer, <Ad Soyad>` | Yerel veya SignTool tabanlı imzalama (`installer/omvix-hub.iss` `UseSignTool`) ile uyumludur. |
| **GitHub Artifact Attestations** *(Sigstore)* | **Ücretsiz** | Evet | Keyless OIDC | — | Build provenance kanıtı sunar, `SHA256SUMS.txt` doğrulamasını tamamlar; Authenticode yerine geçmez. |

> [!NOTE]
> **SmartScreen ve Zaman Damgası (Timestamping):** Omvix Hub tamamen user-mode bir uygulamadır (kernel sürücüsü gerektirmez; isteğe bağlı PawnIO sürücüsü `namazso.eu` imzasıyla ayrı kurulur). Tüm imzalamalarda RFC 3161 SHA-256 zaman damgası (`http://timestamp.acs.microsoft.com` veya sağlayıcı sunucusu) basılır; böylece sertifika süresi dolduğunda bile geçmiş sürümler geçerliliğini korur.

---

## 2. GitHub Actions Otomatik İmzalama (`.github/workflows/release.yml`)

Yayın iş akışı (`.github/workflows/release.yml`) **opt-in (koşullu)** çalışır:
- Gerekli GitHub Secrets tanımlıysa önce `omvix-hub.exe` ve `omvix-cli.exe` imzalanır, ardından `ISCC.exe` ile `OmvixHub-vX.Y.Z-Setup.exe` üretilip o da imzalanır ve en son aşamada Portable `.zip` ve **`SHA256SUMS.txt`** imzalı dosyalar üzerinden oluşturulur.
- Secret'lar henüz tanımlı değilse pipeline kırılmaz; açık bir uyarı (`::warning::`) loglayarak imzasız (SHA-256 doğrulamalı) yayınla devam eder.

### Seçenek A — SignPath.io (Ücretsiz Açık Kaynak Programı) Kurulumu

1. **Başvuru & Proje Oluşturma:**
   - [SignPath Foundation Open Source](https://signpath.org/projects/join/) üzerinden `Borab55/omvix-hub` (`MIT OR Apache-2.0`) için açık kaynak imzalama hesabı oluşturun.
   - SignPath panelinde organizasyonunuzu, projenizi (ör. slug: `omvix-hub`), imzalama politikanızı (`release-signing`) ve GitHub Actions güvenilir kaynak bağlantısını (`Borab55/omvix-hub`) tanımlayın.
2. **GitHub Secrets Tanımlama (`Settings -> Secrets and variables -> Actions`):**
   - `SIGNPATH_ORGANIZATION_ID`: SignPath organizasyon GUID değeri.
   - `SIGNPATH_PROJECT_SLUG`: Proje slug'ı (ör. `omvix-hub`).
   - `SIGNPATH_SIGNING_POLICY_SLUG`: Politika slug'ı (ör. `release-signing`).
   - `SIGNPATH_API_TOKEN`: CI kullanıcısına ait API erişim anahtarı.
   - *(Opsiyonel)* `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG`: Birden fazla Artifact Configuration varsa kullanılacak slug.

### Seçenek B — Azure Trusted Signing (Microsoft Artifact Signing) Kurulumu

1. **Azure Kaynakları:**
   - Azure Portal'da bir **Artifact Signing (Trusted Signing)** hesabı oluşturun, kimlik doğrulamasını (Identity Validation) tamamlayın ve bir **Public Trust** Certificate Profile yaratın.
2. **Entra ID OIDC (Federated Credentials):**
   - Bir Microsoft Entra ID App Registration oluşturun; repo için Federated Credential ekleyin:
     - **Issuer:** `https://token.actions.githubusercontent.com`
     - **Subject / Entity:** `repo:Borab55/omvix-hub:ref:refs/tags/v*` *(veya tag/branch kapsamınız)*
     - **Audience:** `api://AzureADTokenExchange`
   - Bu App Registration'a Artifact Signing hesabı üzerinde **`Artifact Signing Certificate Profile Signer`** (veya `Trusted Signing Certificate Profile Signer`) rolünü verin.
3. **GitHub Secrets Tanımlama:**
   - `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID`
   - `AZURE_TRUSTED_SIGNING_ENDPOINT` (ör. `https://wus2.codesigning.azure.net/` veya `https://eus.codesigning.azure.net/`)
   - `AZURE_TRUSTED_SIGNING_ACCOUNT` (Signing Account adı)
   - `AZURE_TRUSTED_SIGNING_CERT_PROFILE` (Certificate Profile adı)

### Gerekli GitHub Secrets Özet Tablosu

| Sağlayıcı | Secret Adı | Zorunlu mu? | Açıklama |
|---|---|---|---|
| **SignPath.io** | `SIGNPATH_ORGANIZATION_ID` | SignPath için Evet | SignPath Organizasyon kimliği (GUID) |
| **SignPath.io** | `SIGNPATH_PROJECT_SLUG` | SignPath için Evet | SignPath proje kısa adı (`omvix-hub`) |
| **SignPath.io** | `SIGNPATH_SIGNING_POLICY_SLUG` | SignPath için Evet | İmzalama politikası (`release-signing`) |
| **SignPath.io** | `SIGNPATH_API_TOKEN` | SignPath için Evet | GitHub Actions CI API anahtarı |
| **SignPath.io** | `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG` | Hayır | Özel artifact eşlemesi varsa slug |
| **Azure** | `AZURE_CLIENT_ID` | Azure için Evet | Entra ID App Client ID (OIDC) |
| **Azure** | `AZURE_TENANT_ID` | Azure için Evet | Entra ID Tenant ID |
| **Azure** | `AZURE_SUBSCRIPTION_ID` | Azure için Evet | Azure Abonelik ID |
| **Azure** | `AZURE_TRUSTED_SIGNING_ENDPOINT` | Azure için Evet | Bölgesel `*.codesigning.azure.net` URL'si |
| **Azure** | `AZURE_TRUSTED_SIGNING_ACCOUNT` | Azure için Evet | Artifact Signing hesap adı |
| **Azure** | `AZURE_TRUSTED_SIGNING_CERT_PROFILE` | Azure için Evet | Certificate Profile adı |

> [!IMPORTANT]
> İki sağlayıcının secret'ları aynı anda tanımlıysa pipeline öncelik sırasıyla **Azure**, yoksa **SignPath** seçer; hiçbiri tanımlı değilse `none` (uyarılı imzasız mod) çalışır.

---

## 3. Yerel / Inno Setup `SignTool` Kullanımı

[`installer/omvix-hub.iss`](../installer/omvix-hub.iss) içinde koşullu `#ifdef UseSignTool` desteği hazırdır. Yerel sertifika veya SimplySign/Azure CLI ile hem kaldırıcıyı (`unins000.exe`) hem kurulum paketini derleme anında imzalamak için:

```powershell
ISCC.exe `
  /DAppVersion=0.8.1 `
  /DBinDir="C:\...\dist\bin-stage" `
  /DOutputDir="C:\...\dist" `
  /DUseSignTool=1 `
  "/Somvix_sign=signtool.exe sign /fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256 `$f" `
  installer\omvix-hub.iss
```

`/DUseSignTool` verilmediğinde script imzasız biçimde sorunsuz derlenir.

---

## 4. Güncelleyici Yayıncı Sabitleme (`crates/core/src/updater.rs`)

Omvix Hub'ın yerleşik güncelleyicisi varsayılan olarak imzasız veya sabitlenmemiş yayıncı ile otomatik kurulumu engeller (`allow_unsigned_sha256_updates = false` -> `UpdateSignatureStatus::UnpinnedSigner` / `UnsignedSha256Only`). İlk imzalı sürüm yayınlandıktan sonra sabitleme için:

1. İmzalı `omvix-hub.exe` üzerinden sertifikanın kesin `Subject` değerini alın:
   ```powershell
   (Get-AuthenticodeSignature .\dist\omvix-hub.exe).SignerCertificate |
     Format-List Subject, Issuer, Thumbprint, NotAfter
   ```
2. [`crates/core/src/updater.rs`](../crates/core/src/updater.rs) içindeki `PINNED_SIGNER_SUBJECT` sabitini birebir aynı `Subject` dizesiyle güncelleyin:
   ```rust
   pub const PINNED_SIGNER_SUBJECT: Option<&str> = Some("CN=..., O=..., C=...");
   ```
3. Doğrulama testlerini çalıştırın:
   ```powershell
   cargo test -p omvix-core updater
   ```
4. Bundan sonraki tüm sürümlerde `evaluate_authenticode_signature` eşleşen yayıncıyı `UpdateSignatureStatus::AuthenticodeValid` olarak kabul eder; farklı bir `Subject` veya bozuk imza gelirse `Rejected` döndürüp kurulumu durdurur.

---

## 5. İmzalama Sırası ve Bütünlük Kuralı

Authenticode imzası PE dosya başlığına ve bölümlerine eklendiği için dosyanın SHA-256 özetini değiştirir. Pipeline bu nedenle her zaman şu sırayı izler:

1. `omvix-hub.exe` ve `omvix-cli.exe` derlenir, DLL import audit ve duman testinden geçer.
2. *(Varsa)* `omvix-hub.exe` ve `omvix-cli.exe` imzalanır.
3. İmzalanmış `bin-stage` ikilileri paketlenerek `OmvixHub-vX.Y.Z-Setup.exe` derlenir.
4. *(Varsa)* `OmvixHub-vX.Y.Z-Setup.exe` imzalanır.
5. `omvix-hub-windows-x64.zip` *(+ `portable.flag`)* final ikililerden oluşturulur ve `SHA256SUMS.txt` **en son adımda** üretilir.
