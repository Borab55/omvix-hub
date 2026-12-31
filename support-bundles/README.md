# Destek Paketleri (`support-bundles/`)

Bu klasör, kullanıcılardan gelen **gizli/özel** destek paketlerini (`omvix-support-*.zip`) yerel olarak düzenli tutmak içindir.

## Gizlilik Kuralı
- `support-bundles/` altındaki tüm dosya ve alt klasörler (bu `README.md` hariç) `.gitignore` ile Git dışı bırakılmıştır.
- `git add -f` ile bu klasördeki hiçbir arşivi veya log dosyasını **kesinlikle eklemeyin**.
- Kök dizine bırakılan `omvix-support-*.zip`, `omvix-diagnostics*.json` ve `omvix-telemetry*.csv` dosyaları da `.gitignore` kapsamındadır.

## Önerilen Klasör Düzeni

```text
support-bundles/
├── README.md
└── <YYYY-MM-DD>_<board-id>_<etiket>/
    ├── omvix-support-<YYYYMMDD>-<HHMMSS>.zip
    └── extracted/
        ├── config_sanitized.toml
        ├── diagnostics.json
        ├── runtime_summary.json
        ├── crash_guard.json
        ├── battery-service.toml
        ├── battery_health_history.json
        ├── README.txt
        └── logs/
            ├── omvix.log
            └── ...
```

- Yeni bir destek paketi geldiğinde `YYYY-MM-DD_<board-id>_<saat-veya-kisa-etiket>` biçiminde yeni bir klasör oluşturup orijinal `.zip` arşivini içine taşıyın ve içeriğini `extracted/` altına açın.
- İnceleme tamamlandığında yeni/güncellenen kart durumunu [`docs/COMPATIBILITY.md`](../docs/COMPATIBILITY.md) ve gerekirse [`crates/core/src/boards.rs`](../crates/core/src/boards.rs) içinde güncelleyin.
