# Omvix Hub (`v0.9.3`)

[![Release](https://img.shields.io/github/v/release/Borab55/omvix-hub?label=Release&color=0ea5e9)](https://github.com/Borab55/omvix-hub/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078d4)](https://github.com/Borab55/omvix-hub/releases)
![License](https://img.shields.io/badge/License-MIT%20%2F%20Apache--2.0-22c55e)
[![Rust](https://img.shields.io/badge/Built%20with-Rust-f97316)](https://www.rust-lang.org/)
[![Compatibility](https://img.shields.io/badge/Desteklenen%20Cihazlar-102%20Anakart-8b5cf6)](docs/COMPATIBILITY.md)

**HP Victus & OMEN** dizüstü bilgisayarlar için **Rust** ile geliştirilmiş; hafif, telemetrisiz (bulut bağlantısı ve veri toplama yok), güvenli donanım korumalarına sahip performans modu, bağımsız CPU/GPU fan, batarya sağlığı, klavye aydınlatma, ekran yenileme hızı ve FPS overlay kontrol merkezi.

> [!NOTE]
> HP OMEN Gaming Hub'ın ağır arka plan servislerine sade ve hızlı bir alternatif olarak tasarlanmıştır. Kritik BIOS çağrıları salt-okunur doğrulama, anakart uyumluluk kapısı ve otomatik termal güvenlik korumalarıyla sarmalanmıştır.

---

## İçindekiler

- [Öne Çıkan Özellikler](#öne-çıkan-özellikler)
- [Desteklenen Cihazlar ve Uyumluluk Tablosu](#desteklenen-cihazlar-ve-uyumluluk-tablosu)
- [İndirme ve Kurulum (3 Adımda Başlangıç)](#indirme-ve-kurulum-3-adımda-başlangıç)
- [Arayüz Rehberi (Kokpit ve Yan Çekmece)](#arayüz-rehberi-kokpit-ve-yan-çekmece)
- [Kısayollar ve Otomatik Profiller](#kısayollar-ve-otomatik-profiller)
- [Güvenlik Katmanları Özeti](#güvenlik-katmanları-özeti)
- [Dosya Yolları ve Acil Kurtarma (Recovery)](#dosya-yolları-ve-acil-kurtarma-recovery)
- [Teknik Mimari ve CLI (Gelişmiş Kullanıcılar İçin)](#teknik-mimari-ve-cli-gelişmiş-kullanıcılar-için)

---

## Öne Çıkan Özellikler

- **Minimal G-Helper Tarzı Kokpit:** Tek pencerede Performans Modu (Sessiz / Dengeli / Performans), bağımsız CPU & GPU fan kontrolü, hızlı ekran Hz ve batarya limiti seçimi, klavye aydınlatması ve canlı sıcaklık/RPM göstergeleri.
- **Yumuşak Geçişli Çift CPU/GPU Fan Kontrolü:** Her iki fan için ayrı **Otomatik**, **Maksimum**, **Sabit %** ve Turbo Boost kaynaklı 1–2 saniyelik ani sıcaklık sıçramalarını filtreleyen, kulağı yormayan **8 noktalı özel fan eğrisi** (isteğe bağlı **Fanları Bağla** seçeneğiyle).
- **Bilgisayar Kapalıyken Bile Çalışan Batarya Şarj Limiti:** `%60` Masaüstü, `%80` Dengeli, `%90` Seyahat veya özel eşikler; tek seferlik **%100 Seyahat Şarjı** (dolum/süre sonunda otomatik sıfırlanır) ve uygulama kapalıyken/uykuda/kapanmada limiti koruyan isteğe bağlı **OmvixBatteryService**.
- **Intel ve AMD Ryzen CPU Sıcaklık Desteği:** Sürücü kurulumu gerektirmeyen ACPI sıcaklık yedeği ve daha hassas çekirdek sıcaklığı için tek tıkla imzalı **PawnIO** kurulumu (Intel için `IntelMSR`, AMD Ryzen için `AMDFamily17`).
- **Anti-Cheat Uyumlu Ekran Üstü FPS & Kaynak Göstergesi:** Oyunlara DLL enjeksiyonu yapmadan Windows ETW üzerinden canlı FPS, kare süresi ve `%1 low` takibi; 6 ekran konumu, şeffaflık, ölçek, seçilebilir metrikler, kısa zaman grafikleri ve genel aç/kapa kısayolu (`Ctrl+Shift+F`).
- **Klavye Aydınlatma & Ekran Kontrolü:** 4 bölgeli RGB ve tek renk beyaz klavye desteği, ekran yenileme hızı (`60Hz` / `144Hz` / `165Hz` vb.) ve dizüstünün kendi `Fn` tuşlarıyla yapılan değişikliklerin otomatik algılanıp arayüze yansıtılması.
- **Otomatik Profiller, Temalar ve Canlı Loglama:** Priz/Pil (AC/DC) geçiş profilleri, çalışan oyun/uygulama (`.exe`) bazlı otomatik profiller, paylaşılabilir özel temalar ve yeniden başlatma gerektirmeyen canlı log seviyesi/boyut ayarları.

---

## Desteklenen Cihazlar ve Uyumluluk Tablosu

**Durum İşaretleri:** ✅ Çalışıyor · ⚠️ Kısmi / Notlu · ❌ Donanım Yok · 🧪 Doğrulama Bekliyor

### Canlı Destek Paketiyle Doğrulanmış Cihazlar

| Model | Anakart (`Board ID`) | CPU / GPU | Fan & Modlar | CPU Sıcaklık | Klavye | Batarya Limiti | GPU MUX |
| :--- | :---: | :--- | :---: | :---: | :---: | :---: | :---: |
| **HP Victus 16-r1xxx** | `8C99` | Intel i7-14700HX / RTX 4070 | ✅ Çift fan (`Auto` / `Max` / `Özel`) | ✅ PawnIO (`IntelMSR`) | ✅ RGB | ✅ Doğrulandı | ✅ |
| **HP Victus 15-fb0xxx** | `8A3E` | AMD Ryzen 5 5600H / GTX 1650 | 🧪 `Max` ✅, `Auto` (`v0.9.3`) testi bekleniyor | 🧪 ACPI + PawnIO (`AMDFamily17`) testi bekleniyor | ✅ Tek Renk Beyaz | 🧪 Test bekleniyor | ❌ Donanım Yok |

### Veritabanında Tanınan Diğer HP Victus & OMEN Aileleri (102 Anakart)

| Aile / Termal Şema | Doğrulanmış | Topluluk | Upstream `hp-wmi` | Toplam Anakart |
| :--- | :---: | :---: | :---: | :---: |
| **Victus S** (`0x50 / 0x30 / 0x31`) | 1 (`8C99`) | 3 | 5 | **9** |
| **Victus** (`0x03 / 0x00 / 0x01`) | 1 (`8A3E`) | 3 | 3 | **7** |
| **OMEN V1** (`0x50 / 0x30 / 0x31`) | — | 3 | 28 | **31** |
| **OMEN V0** (`0x02 / 0x00 / 0x01`) | — | — | 55 | **55** |
| **Toplam** | **2** | **9** | **91** | **102** |

> Listede bulunmayan yeni bir HP Victus / OMEN modeli algılandığında uygulama salt-okunur donanım problarıyla cihaz yeteneklerini otomatik olarak tespit eder. Tüm anakart kodları (`board_id`), BIOS notları ve teknik detaylar için **[tam uyumluluk matrisine (`docs/COMPATIBILITY.md`)](docs/COMPATIBILITY.md)** bakabilirsiniz.

> [!TIP]
> **Kendi Cihazınızı Listeye Ekletin:** Omvix Hub içinde **Ekstra -> Tanılama & Geçmiş -> Destek Paketi (.zip)** butonuna tıklayın ve oluşan arşivi [GitHub Issues](https://github.com/Borab55/omvix-hub/issues) üzerinden paylaşın. Kullanıcı adınız, bilgisayar adınız ve kullanıcı klasör yollarınız destek paketinden **otomatik olarak gizlenir (maskelenir)**.

---

## İndirme ve Kurulum (3 Adımda Başlangıç)

### 1. Sürümü İndirin
[GitHub Releases](https://github.com/Borab55/omvix-hub/releases/latest) sayfasından ihtiyacınıza uygun paketi seçin:

- **Windows Kurulum Dosyası (`OmvixHub-v0.9.3-Setup.exe` — Önerilen):**
  - `C:\Program Files\OmvixHub\` altına kurar, Başlat Menüsü (isteğe bağlı Masaüstü) kısayolu oluşturur.
  - Kurulum sırasında *"Windows ile yönetici olarak başlat (UAC onayı sormadan)"* seçeneğini işaretleyebilirsiniz.
  - Windows **Ayarlar > Uygulamalar** üzerinden kaldırıldığında arka plan servisini, zamanlanmış görevi ve program klasörünü temizler; etkileşimli kaldırmada ayar/log dosyalarını silmek isteyip istemediğinizi sorar.
- **Taşınabilir Sürüm (`omvix-hub-windows-x64.zip`):**
  - Hazır `portable.flag` dosyası içerir. İstediğiniz klasöre çıkarıp çalıştırdığınızda ayarlar ve loglar doğrudan uygulamanın yanındaki `data/` klasöründe tutulur; `Program Files` kopyalama ve oto-başlatma onarımı devre dışı kalır.
- **WinGet (Şablon Hazır — `packaging/winget/`):**
  - Resmi `microsoft/winget-pkgs` şeması (`1.6.0`) ile uyumlu manifestler hazırdır; kabul sonrasında `winget install Borab55.OmvixHub` ile kurulabilir.

> [!IMPORTANT]
> **Windows SmartScreen Uyarısı Hakkında:** Omvix Hub açık kaynaklı ve şu an için Authenticode sertifikasız olarak yayınlandığından Windows ilk çalıştırmada *"Windows bilgisayarınızı korudu"* uyarısı gösterebilir. İndirdiğiniz dosyanın bütünlüğünü aynı sürüm sayfasındaki `SHA256SUMS.txt` ile doğruladıktan sonra **Ek bilgi -> Yine de çalıştır** seçeneğiyle devam edebilirsiniz. Kod imzalama hazırlığı (`SignPath.io` / `Azure Trusted Signing`) için [`docs/CODE_SIGNING.md`](docs/CODE_SIGNING.md) belgesine göz atabilirsiniz.

### 2. İlk Çalıştırma ve Kurulum Sihirbazı
1. `omvix-hub.exe` dosyasını **Yönetici olarak** başlatın (HP BIOS fan, güç ve batarya kontrolleri Yönetici yetkisi gerektirir).
2. Açılan 4 adımlı sihirbazda sırasıyla **Dil** (`Türkçe` / `English`), **çakışan yazılım kontrolü** (ör. OMEN Gaming Hub arka plan servisleri), isteğe bağlı **Windows ile otomatik başlatma** ve **OmvixBatteryService** kurulumunu tamamlayın.

### 3. Günlük Kullanım
- Pencere sağ alt köşeye sabitlenebilir; dışarı tıkladığınızda **Sistem Tepsisi'ne** gizlenir.
- **Tepsi İkonu** üzerinden tek tıkla pencereyi açıp kapatabilir; sağ tık menüsüyle Performans Modu, Fan Modu, Batarya Limiti ve Overlay HUD'ı hızlıca yönetebilirsiniz.
- Varsayılan kısayollar: **`Ctrl+Shift+O`** (pencereyi aç/gizle) ve **`Ctrl+Shift+F`** (ekran üstü FPS Overlay aç/gizle).

> [!TIP]
> **Bilgisayar Kapalıyken Şarj Limitinin Korunması:** Windows **Hızlı Başlatma (Fast Startup)** ayarı kapalı veya uyku/kapanma sonrası batarya limitinin durumunu merak ediyorsanız **Ekstra -> Tanılama & Geçmiş** sekmesinden `HiberbootEnabled` bilgisini anlık görebilirsiniz.

---

## Arayüz Rehberi (Kokpit ve Yan Çekmece)

Ana kokpitin altındaki 4 sekme, kokpitin solunda açılan detay çekmecesini yönetir:

| Bölüm / Sekme | Ne İşe Yarar? | Öne Çıkan Özellikler |
| :--- | :--- | :--- |
| **Kokpit (Ana Pencere)** | Günlük tek bakışta kontrol | Performans Modu (Sessiz / Dengeli / Performans), CPU/GPU sıcaklık & RPM, Fan & Şarj hızlı butonları, Klavye aydınlatma, Geri Al / Gizle / Çıkış, sürüme tıklayıp güncelleme kontrolü |
| **Grafikler -> İzleme & Overlay** | Canlı sistem izleme & HUD | CPU/GPU yükü, sıcaklığı ve gücü, kasa sıcaklığı, RAM/Disk/Ağ, CSV dışa aktarma; **Ekran Üstü Overlay** (FPS, `%1 low`, konum, şeffaflık, ölçek, sparkline grafikleri) |
| **Fan + Güç -> CPU** | İşlemci gücü & gelişmiş soğutma | Windows Güç Modu, Turbo Boost, PL1/PL2 Watt sınırları, 8 noktalı CPU fan eğrisi ve **Gelişmiş Soğutma & Güvenlik Ayarları** (Termal Guard eşikleri, histerezis, keep-alive, düşük devir izleme) |
| **Fan + Güç -> GPU** | Ekran kartı & ikinci fan | GPU saat hızları, VRAM & kısma durumu, bağımsız 8 noktalı GPU fan eğrisi, BIOS MUX Grafik Modu (Hybrid / Discrete / Optimus — donanım destekliyorsa) |
| **Fan + Güç -> Profiller** | Otomatik kural motoru | Priz/Pil (AC/DC) profilleri, çalışan `.exe` bazlı uygulama profilleri (kapanınca eski ayarları otomatik geri yükler) |
| **Batarya** | Pil sağlığı & servis kontrolü | `%60` / `%80` / `%90` / `%100` ve özel profiller, Tek Seferlik `%100` Şarj, Pil Sağlığı geçmiş grafiği, `OmvixBatteryService` yönetimi |
| **Ekstra -> Görünüm & Tema** | Arayüz kişiselleştirme | Hazır ve kayıtlı özel temalar, 12 renkli tema editörü, köşe yuvarlaklığı ve çerçeve kalınlığı, yazı tipi ölçeği, Yüksek Kontrast, tema paylaşım kodları |
| **Ekstra -> Aydınlatma & Ekran** | Klavye & Panel yenileme | RGB / beyaz aydınlatma profil kütüphanesi, harici `Fn` tuşu senkronizasyonu ve ekran yenileme hızı (`Hz`) seçimi |
| **Ekstra -> Kısayollar** | Tuş atamaları | OMEN tuşu davranışı, genel pencere kısayolu (`Ctrl+Shift+O` vb.) canlı yakalama, özel uygulama başlatma |
| **Ekstra -> Tanılama & Geçmiş** | Sorun giderme & Geri Al | Son 10 donanım değişikliği ve tek tık **Geri Al (Undo)**, donanım kontrolleri, `HiberbootEnabled` (Hızlı Başlatma) durumu, JSON ve **Destek Paketi (.zip)** dışa aktarma |
| **Ekstra -> Ayarlar** | Sistem & Güncellemeler | **Çalışma Konumu ve Sürüm** kartı (`Kurulu` / `Taşınabilir` / `Özel`), dil, canlı log seviyesi/boyut/temizleme, güncelleme kontrolü, PawnIO sensör kurulumu |

---

## Kısayollar ve Otomatik Profiller

- **Priz / Pil (AC/DC) Otomasyonu:** Şarj kablosu takıldığında veya çıkarıldığında performans modunu, fan modunu/eğrisini, ekran `Hz` değerini ve klavye aydınlatmasını otomatik değiştirir.
- **Uygulama (`.exe`) Profilleri:** Öncelik sırasına göre çalışan oyun/uygulama `.exe` dosyalarını takip eder. Uygulama kapandığında kısa bir doğrulamanın ardından önceki ayarlarınızı (CPU ve GPU fan dahil) geri yükler.
- **Harici Donanım Senkronizasyonu:** Dizüstünün kendi `Fn` kısayollarıyla yapılan klavye aydınlatması, ekran `Hz`, CPU Turbo Boost ve Windows Güç Modu değişiklikleri otomatik algılanıp arayüze ve ayarlara yansıtılır; uyku dönüşünde dışarıdan kapattığınız klavye ışığı zorla geri açılmaz.
- **Eski `Eco` Ayar Uyumluluğu:** Eski `Eco` modu **Sessiz** (`Quiet`) altında birleştirilmiştir; eski `config.toml` dosyalarındaki `"Eco"` değerleri sorunsuz şekilde `Quiet` olarak açılır.

---

## Güvenlik Katmanları Özeti

| Koruma Katmanı | Tetiklenme Koşulu | Uygulanan Güvenli Davranış |
| :--- | :--- | :--- |
| **Anakart Uyumluluk Kapısı** | Doğrulanmamış veya liste dışı anakart kimliği | Güvenli `hp-wmi` şeması dışındaki deneysel yazımları engeller; kurtarma (`Auto`) komutları her zaman açık kalır. |
| **Thermal Safety Guard** | Aşırı ısınma veya aktif yüklü fan kanalının kritik devir altına düşmesi | Zorunlu **Acil Max Fan** devreye alır (Gelişmiş Soğutma Ayarları altından eşikleri düzenlenebilir veya kapatılabilir). |
| **Sensor-Loss Guard** | Tüm sıcaklık sensörlerinin `> 6 saniye` okunamaması | Aktif özel/manuel fan modunda kör kalmamak için fanları BIOS `Auto` kontrolüne alır (`Auto` moddayken gereksiz yazım/uyarı üretmez). |
| **Crash-Loop Safe Mode** | Ardışık 3 başlatmada donanım yazımından sonra erken çökme (veya **`Shift`** / `--safe-mode`) | Uygulamayı salt-okunur **Güvenli Mod**'da açar; hiçbir donanım ayarı yazılmaz. |
| **BIOS Fan Keep-Alive** | HP BIOS'un ~120 saniyelik manuel fan zaman aşımı | Etkin özel/manuel fan modlarında sessiz periyodik tazeleme göndererek fanların beklenmedik şekilde düşmesini önler. |
| **Güncelleme & DLL Güvenliği** | Başlatma ve güncelleme aşaması | Sistem DLL dizinlerini sertleştirir; güncellemeleri yalnızca sabit GitHub repo adreslerinden indirip SHA-256 ve imza kontrolünden geçirir. |

---

## Dosya Yolları ve Acil Kurtarma (Recovery)

| Tür | Konum |
| :--- | :--- |
| **Kullanıcı Ayarları (`config.toml`)** | `%APPDATA%\OmvixHub\config.toml` *(Portable modda `<exe>\data\config.toml`)* |
| **Çökme Koruması (`crash_guard.json`)** | `%APPDATA%\OmvixHub\crash_guard.json` *(Portable modda `<exe>\data\crash_guard.json`)* |
| **Pil Sağlığı Geçmişi** | `%APPDATA%\OmvixHub\battery_health_history.json` *(Portable modda `<exe>\data\battery_health_history.json`)* |
| **Uygulama Logları (Dönen Dosyalar)** | `%LOCALAPPDATA%\OmvixHub\logs\omvix.log` *(Portable modda `<exe>\data\logs\omvix.log`)* |
| **Arka Plan Servis Konumu** | `C:\Program Files\OmvixHub\` ve `C:\ProgramData\OmvixHub\` |

### Acil Kurtarma Adımları
1. Açılışta klavyeden **`Shift`** tuşunu basılı tutarak veya `omvix-hub.exe --safe-mode` komutuyla **Güvenli Mod**'da başlatın.
2. Veya yönetici PowerShell üzerinden anında BIOS varsayılanlarına dönün:
   ```powershell
   omvix-cli.exe fan set auto
   omvix-cli.exe battery auto
   ```
3. Tüm yazılım ve donanım ayarlarını fabrika durumuna çevirmek için **Ekstra -> Ayarlar -> Tüm Varsayılanları Geri Yükle** butonunu kullanabilirsiniz.

---

## Teknik Mimari ve CLI (Gelişmiş Kullanıcılar İçin)

```mermaid
flowchart LR
    UI["egui Kokpit & Cekmece (UI)"] -->|"WorkerCommand"| Worker["Arka Plan Worker Thread"]
    Tray["Sistem Tepsisi & Kisayollar"] -->|"AppSignal / Olay"| Worker
    Worker -->|"SharedState + Telemetry"| UI

    Worker -->|"root\\WMI hpqBIntM"| WMI["HP WMI BIOS (Fan / Guc / MUX / Sarj)"]
    Worker -->|"NVML & EMI & ACPI"| Telemetry["Donanim Telemetri Katmani"]
    Worker -->|"IntelMSR / AMDFamily17"| PawnIO["PawnIO Surucusu (CPU Sicakligi)"]
    Worker -->|"battery-service.toml"| Service["OmvixBatteryService (SYSTEM)"]
    Service -->|"0x2B Sarj Limiti"| WMI
```

```powershell
# Salt-okunur donanım kontrolü ve anakart raporu
omvix-cli.exe probe
omvix-cli.exe export-diagnostics --out C:\Temp\diag.json

# Canlı CPU / GPU / Fan / Batarya telemetrisi ve log bilgileri
omvix-cli.exe telemetry
omvix-cli.exe logs-path
omvix-cli.exe display list
omvix-cli.exe tuning status

# Yönetici yetkili donanım kontrolleri
omvix-cli.exe thermal set balanced       # quiet | balanced | performance
omvix-cli.exe fan set max                # auto | max
omvix-cli.exe fan set manual --speed 65  # 0..100 (sadece manual modunda)
omvix-cli.exe battery status
omvix-cli.exe battery set-mode inhibit   # auto | inhibit | hold

# Hızlı güvenli fabrika moduna dönüş (Acil Kurtarma)
omvix-cli.exe fan set auto
omvix-cli.exe battery auto
```

Değişiklik geçmişi için [`CHANGELOG.md`](CHANGELOG.md), kod imzalama kılavuzu için [`docs/CODE_SIGNING.md`](docs/CODE_SIGNING.md) ve tüm anakart listesi için [`docs/COMPATIBILITY.md`](docs/COMPATIBILITY.md) belgelerine bakabilirsiniz.
