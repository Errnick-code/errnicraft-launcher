# ERRNICRAFT Launcher

Лаунчер Minecraft-сервера **ERRNICRAFT**: скачивает и обновляет сборку по протоколу ClientSync, ставит игру и Fabric Loader, управляет аккаунтами и запускает игру.

- Minecraft **26.1.2** + Fabric Loader
- Синхронизация сборки с `modpack.errnicraft.ru` (проверка хэшей, докачка повреждённого, откат при отмене)
- Аккаунты: Microsoft (вход в приложении) и офлайн
- Встроенный установщик сборки с выбором файлов и постоянными исключениями
- Страницы: Главная (онлайн сервера), Установщик, Контент, Файлы, Логи, Настройки, Аккаунт
- Автообновление лаунчера с GitHub: новый exe — в папку «Загрузки», старый удаляется сам

## Установка

Скачайте `errnicraft-launcher.exe` со страницы [Releases](https://github.com/Errnick-code/errnicraft-launcher/releases) и запустите. Отдельная установка не нужна.

Все данные лаунчера (аккаунты, настройки, сборка) лежат в `%APPDATA%\errnicraft\` и не зависят от того, где лежит exe.

## Требования

- Windows 10/11
- Минимум 10 ГБ свободного места на диске и 6 ГБ ОЗУ (сборка тяжёлая)
- Java 25 подхватится сама, если найдётся; если нет — лаунчер предложит скачать Temurin 25

## Сборка из исходников

Нужны Node.js 18+ и Rust (stable).

```powershell
npm install
npm run build
cargo build --release --manifest-path src-tauri/Cargo.toml
```

Готовый exe: `src-tauri/target/release/errnicraft-launcher.exe`.

## Версии

Первая версия — **1.0.0**. Каждая следующая правка увеличивает минорную часть: 1.1.0, 1.2.0 и так далее. История версий и exe для скачивания — в [Releases](https://github.com/Errnick-code/errnicraft-launcher/releases), а прямо в лаунчере — плитка «Обновление лаунчера» на главной.

## Лицензия

GPL-3.0-only — см. файл [LICENSE](LICENSE).
