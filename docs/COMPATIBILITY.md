# Donanım Uyumluluk Matrisi (`COMPATIBILITY.md`)

Bu belge, **Omvix Hub**'ın gerçek kullanıcı destek paketleri (`support-bundles/`) ve upstream Linux çekirdeği `hp-wmi.c` tabloları üzerinden hangi HP Victus / OMEN dizüstü bilgisayarlarda ne düzeyde çalıştığını izleyen **canlı** uyumluluk tablosudur.

## Durum İşaretleri
- ✅ **Çalışıyor:** Gerçek destek paketi veya canlı cihaz testiyle doğrulandı.
- ⚠️ **Kısmi / Notlu:** Çalışıyor ancak donanıma özgü bilinen istisna / kısıt var.
- ❌ **Donanım Yok:** Cihaz BIOS'u / donanımı bu özelliği sunmuyor.
- 🧪 **Doğrulama Bekliyor:** Kod desteği eklendi, güncel sürümde kullanıcı geri bildirimi / yeni destek paketi bekleniyor.

---

## 1. Canlı Destek Paketiyle Doğrulanmış Cihazlar (`Verified`)

| Board ID | Model / Platform | CPU / GPU | BIOS | Termal Şema | `0x1A` Paket | Fan RPM / `0x2F` | `Max` / `Auto` Fan | CPU Sıcaklık | Kasa (`0x23`) | GPU MUX (`0x52`) | Klavye (`0x20009`) | Batarya (`0x2B`) | Son Paket |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **`8C99`** | HP Victus 16-r1xxx | Intel i7-14700HX / RTX 4070 | `F.19` / `F.20` | `VictusS` (`0x50/0x30/0x31`) | 4 bayt (`byBios`) | ✅ 2 fan (`58/61`) | ✅ | ✅ PawnIO (`IntelMSR.bin`) | ✅ | ✅ | ✅ `SingleZoneRgb` (`07 42`) | ✅ (`00`/`03`/`04` doğrulandı) | Referans cihaz |
| **`8A3E`** | HP Victus 15-fb0xxx | AMD Ryzen 5 5600H / GTX 1650 | `F.22` | `Victus` (`0x03/0x00/0x01`) | 2 bayt (`[FF, mode]`) | ✅ 2 fan (`58/55`, `0x2C=21`) | 🧪 `Max` ✅, `Auto` (`0x1A` 2-bayt + `0x27=0` güvenli dönüş) testi bekleniyor | 🧪 ACPI Thermal Zone + PawnIO `AMDFamily17.bin` (`0x59800`) testi bekleniyor | ❌ (`0x23` → `0°C`) | ❌ (`rc=3`) | ✅ `WhiteBacklight` (`06 32`, RGB stub notu) | 🧪 `02 FF 01 00` gözlendi (Adaptive Battery Optimizer / yazım testi bekleniyor) | `2026-12-29` (`v0.9.2`) |

### `8A3E` (`HP Victus 15-fb0xxx`, `v0.9.2` Paket Bulguları)
- `v0.9.2` paketinde 4 baytlık `0x1A [0xFF, mode, 0x01, 0x00]` çağrısı `WDM specific return code: 31 (0x80041001)` döndürdü ve `FanMode::Auto` geçişi `Max` fanda kilitli kaldı. `v0.9.3` ile `Victus` için **2 bayt `0x1A`**, **`Quiet=0x03`** ve `0x27 [0]` sonrası `0x1A` hata verse bile `Auto` geçişini kilitlemeyen koruma eklendi.
- `0x20009 / 0x01` yanıtı `06 32` döndürse de `Victus 15-fb0xxx` fiziksel olarak **tek renk beyaz aydınlatmalıdır** (`keyboard_white_only_stub = true`).
- `v0.9.2`'de `cpu_temp_c = null` ve `0x23 = 0°C` olduğundan GTX 1650 uyuduğunda `SensorLossGuard` yanlış tetikleniyordu. `v0.9.3` ile: (1) `Auto` modunda gereksiz `SensorLossGuard` bastırıldı, (2) sürücüsüz `MSAcpi_ThermalZoneTemperature` fallback eklendi, (3) AMD Ryzen için pinlenmiş SHA-256 ile `AMDFamily17.bin` (`ioctl_read_smn(0x00059800)`) desteği eklendi.

---

## 2. Veritabanında Tanınan Diğer Kartlar (`Community` & `UpstreamHpWmi`)

Aşağıdaki kartlar [`crates/core/src/boards.rs`](../crates/core/src/boards.rs) içinde kayıtlıdır; Deneysel Mod onayı olmadan güvenli `hp-wmi.c` termal şemasıyla çalışırlar. Destek paketi geldikçe Bölüm 1'e taşınırlar.

| Aile / Şema | Kayıt Düzeyi | Anakart Kodları (`board_id`) |
| :--- | :--- | :--- |
| **`VictusS`** (`0x50/0x30/0x31`, 4 bayt `0x1A`) | `Community` | `8C9C`, `8BBE`, `8BD5` |
| **`VictusS`** | `UpstreamHpWmi` | `8B2F`, `8BD4`, `8C30`, `8C9A`, `8DE1` |
| **`Victus`** (`0x03/0x00/0x01`, 2 bayt `0x1A`) | `Community` | `8A3D`, `8A25`, `8A4F` |
| **`Victus`** | `UpstreamHpWmi` | `88EE`, `88F8`, `8A26` |
| **`OmenV1`** (`0x50/0x30/0x31`, 4 bayt `0x1A`) | `Community` | `8A15`, `8BAB`, `8A16` |
| **`OmenV1`** | `UpstreamHpWmi` | `88D2`, `8A44`, `8A4D`, `8BA9`, `8BAA`, `8BB3`, `8BC2`, `8BCA`, `8BCD`, `8C76`, `8C77`, `8C78`, `8CC0`, `8D24`, `8D26`, `8D3F`, `8D40`, `8D41`, `8D42`, `8D87`, `8D88`, `8DD0`, `8DD6`, `8E35`, `8E41`, `8F06`, `8F1C`, `8F21` |
| **`OmenV0`** (`0x02/0x00/0x01`, 2 bayt `0x1A`) | `UpstreamHpWmi` | `84DA`, `84DB`, `84DC`, `8572`, `8573`, `8574`, `8575`, `8600`, `8601`, `8602`, `8603`, `8604`, `8605`, `8606`, `8607`, `860A`, `8746`, `8747`, `8748`, `8749`, `874A`, `8786`, `8787`, `8788`, `878A`, `878B`, `878C`, `87B5`, `886B`, `886C`, `88C8`, `88CB`, `88D1`, `88F4`, `88F5`, `88F6`, `88F7`, `88FD`, `88FE`, `88FF`, `8900`, `8901`, `8902`, `8912`, `8917`, `8918`, `8949`, `894A`, `89EB`, `8A17`, `8A18`, `8A42`, `8A43`, `8BAD`, `8C58` |

> [!TIP]
> Listede olmayan yeni bir HP Victus / OMEN kartı algılandığında uygulama salt-okunur `0x28` (`ThermalPolicyVersion`), `0x2C` (`FanType`), `0x2F` (`FanTable`), `0x52` (`MUX`), `0x23` (`Chassis`) ve `MSAcpi_ThermalZoneTemperature` problarıyla yetenekleri otomatik çıkarır.

---

## 3. Kendi Laptopunuzu Nasıl Ekletebilirsiniz?

HP Victus veya OMEN dizüstü bilgisayarınızı bu tabloda doğrulamak veya desteklenmeyen bir özelliği bildirmek için:
1. **Omvix Hub** içinde **Ekstra -> Tanılama & Geçmiş -> Destek Paketi (.zip)** butonuna tıklayın.
2. Oluşan `.zip` dosyasını [GitHub Issues](https://github.com/Borab55/omvix-hub/issues) üzerinde yeni bir kayıt açarak ekleyin ve çalışan/çalışmayan özellikleri kısaca yazın (ör. Auto/Max fan, CPU sıcaklığı, klavye ışığı, batarya limiti).
3. **Gizlilik Notu:** Destek paketi oluşturulurken Windows kullanıcı adınız, bilgisayar adınız ve kullanıcı klasör yollarınız otomatik olarak gizlenir (maskelenir).

---

## 4. Yeni Destek Paketi Sonrası Güncelleme Protokolü

Her yeni `support-bundles/<YYYY-MM-DD>_<board-id>_<etiket>/` paketi incelendiğinde:
1. `diagnostics.json` (`identity`, `capabilities`, `probes`, `acpi_thermal_zones`) ve `runtime_summary.json` (`resolved_thermal_scheme`, `cpu_temp_source`, `emi_channels`, `battery_status`, `detected_keyboard_type`) alanlarını kontrol et.
2. `logs/omvix.log` içinde WMI `0x1A`, `0x27`, `0x2E`, `0x2B` ve `SensorLossGuard` satırlarını doğrula.
3. Gerekli quirk veya kart profilini [`crates/core/src/boards.rs`](../crates/core/src/boards.rs) içinde güncelle (`BoardVerificationTier::Verified` + `BoardQuirks`).
4. Bu dosyadaki **Bölüm 1** satırını (`✅` / `⚠️` / `❌` / `🧪`), BIOS sürümünü ve son paket tarihini güncelle.
5. `omvix-core` + `omvix-windows` birim testlerine ilgili kartın ham probe baytlarıyla regresyon testi ekle.
