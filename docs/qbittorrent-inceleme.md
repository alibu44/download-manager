# qBittorrent 5.1.0 inceleme raporu (torrent/magnet özellikleri)

Hedef: `C:\Program Files\qBittorrent\qbittorrent.exe` (PE32+, x86_64, 41 671 168 bayt,
SHA-256 `3e6d8ef923b97bbb373d5175f3919757907909e266752deda09275f7f66f65e7`).
Amaç kod kopyalamak değil; qBittorrent'in torrent/magnet tarafındaki **özellik listesini ve tasarım
fikirlerini** ikili dosyadan alınmış kanıtla çıkarmak ve her birinin `librqbit 9.1.0` (projede
`Cargo.toml`: `librqbit = "=9.1.0"`) üzerinde ne kadar yapılabilir olduğunu söylemek.

## Kısa özet

- qBittorrent 5.1.0 bu kurulumda **libtorrent 1.2.20** ile derlenmiş (`libtorrent/1.2.20.0`,
  0x141f1bb00), Qt 6.9.0, Boost 1.86. Arayüz (Qt Widgets), WebUI (gömülü `:/www`), RSS, arama
  motoru (Python `nova3`) ve tüm ayarlar tek bir statik ikili dosyada.
- Neredeyse tüm davranış **ayar anahtarlarıyla** (`BitTorrent/Session/...`, `Preferences/...`,
  `RSS/...`) ve **WebAPI eylem adlarıyla** (`/api/v2/<scope>/<action>`) ikili dosyada açıkça görünüyor;
  bu da özellik listesini çok güvenilir şekilde çıkarmamızı sağladı.
- Windows'ta `.torrent`/`magnet:` ilişkilendirmesini **kurulum programı** yazmış (kayıt defterinde
  `qBittorrent.File.Torrent`, `qBittorrent.Url.Magnet`, `Capabilities`, `RegisteredApplications`).
  5.1.0 ikili dosyasında ProgID/`Software\Classes` dizgileri **bulunamadı**; uygulama kullanıcıyı
  Windows "Varsayılan Programlar" ekranına yönlendiren bir ipucu metni gösteriyor.
- librqbit 9.1.0 şunları **doğrudan** veriyor (kaynak kodunda doğrulandı): magnet ayrıştırma (v1 `btih`,
  v2 `btmh`, `tr`, `dn`, `so=`), dosya seçimi (`only_files`, `only_files_regex`, çalışırken
  `update_only_files`), duraklat/devam/sil, global hız limiti (çalışırken değiştirilebilir), ekleme
  anında torrent başına hız limiti, oturum geneli ek tracker listesi, DHT aç/kapa, LSD aç/kapa,
  UPnP port yönlendirme, P2P biçimli IP engelleme listesi, akış (`FileStream`), torrent oluşturma.
- librqbit 9.1.0'da **bulamadıklarımız**: sıralı indirme bayrağı, ilk/son parça önceliği, dosya
  başına öncelik seviyeleri (yalnızca seçili/seçili değil var), oran/süre paylaşım limitleri, kuyruk
  sistemi, süper seed, NAT-PMP, protokol şifreleme (MSE/PE), PeX'i kapatma anahtarı, var olan
  torrente çalışırken tracker ekleme için açık API. Bunların bir kısmını kendi katmanımızda
  (durum izleme + duraklat/devam) kurabiliriz; bir kısmı librqbit'e yama gerektirir.

## Yapmamız gerekenler (öncelik sırasıyla)

| # | Özellik | Neden | librqbit 9.1.0 ile |
|---|---|---|---|
| 1 | **Magnet + .torrent alma ve Windows ilişkilendirmesi** (ProgID + Capabilities + RegisteredApplications, `.magnet` dosyası, "Varsayılan uygulamalar" yönlendirmesi) | Kullanıcının torrenti bize getirmesinin ana yolu | Evet. Ayrıştırma librqbit'te; kayıt defteri kurulum/uygulama işi |
| 2 | **"Torrent ekle" diyaloğu**: kayıt yolu + geçmiş, dosya ağacı ve seçim, meta veri beklerken "Meta veri alınıyor...", içerik düzeni (Orijinal / Alt klasör oluştur / Alt klasör oluşturma), durdurulmuş başlat, durdurma koşulu (Meta veri alındı / Dosyalar denetlendi), kategori, etiket, kuyruğun başına ekle, boş disk alanı | qBittorrent'in en çok kullanılan ekranı | Büyük kısmı evet (`list_only`, `only_files`, `paused`, `output_folder`, `sub_folder`). Durdurma koşulu ve kuyruk bizim katmanda |
| 3 | **Tracker yönetimi**: yeni indirmelere otomatik eklenen tracker listesi + **URL'den** tracker listesi çekme; aynı torrent tekrar eklenince tracker birleştirme (özel torrentte yasak) | Magnet hızını ciddi artırır | Ekleme anında evet (`AddTorrentOptions.trackers`, `SessionOptions.trackers`). Çalışan torrente tracker ekleme için açık API bulamadım (belirsiz) |
| 4 | **Hız limitleri**: global indirme/yükleme, **alternatif hız** + zamanlayıcı (her gün / hafta içi / hafta sonu, başlangıç-bitiş saati) | Basit ve çok istenen | Global: evet, çalışırken değiştirilebilir. Torrent başına: yalnızca eklerken (çalışırken değiştirme açık değil) |
| 5 | **Paylaşım limitleri**: oran, toplam seed süresi, **etkin olmayan** seed süresi; eylem: durdur / kaldır / kaldır+dosyalar / süper seed | Seed davranışını kontrol | librqbit'te yok; istatistikleri (`stats()`) izleyip `pause`/`delete` ile kendimiz yaparız. Süper seed yapılamaz |
| 6 | **Kuyruk sistemi**: azami etkin indirme/yükleme/toplam, yavaş torrentleri sayma (eşik hız + süre), azami eşzamanlı denetim | Çok torrentte kaynak yönetimi | librqbit'te yok; kendi zamanlayıcımızla `pause`/`unpause` |
| 7 | **Kategoriler, etiketler, otomatik yol (TMM)**, tamamlanmamışlar için ayrı yol, `.!qB` uzantısı | Düzen ve kayıt yolu kuralları | Bizim katmanda. Tamamlanınca taşıma için librqbit'te taşıma API'si doğrulamadım (belirsiz) |
| 8 | **DHT / PeX / LSD / UPnP** ayarları + durum çubuğunda DHT düğüm sayısı | Ağ ayarları sayfası | DHT, LSD, UPnP: evet (oturum kurulurken). PeX hep açık, kapatma yok. NAT-PMP ve şifreleme yok |
| 9 | **IP filtresi** (dosyadan) + elle yasaklı IP listesi | Güvenlik/gizlilik | P2P metin biçimi (`ad:başlangıç-bitiş`) evet, `file://` destekli, oturum başında yükleniyor. `.dat` (eMule) ve `.p2b` için dönüştürücü gerekir; değişiklik için oturumu yeniden kurmak gerekir |
| 10 | **İzlenen klasörler**, tamamlanınca/eklenince **harici program** (`%N %L %G %F %R %D %C %Z %T %I %J %K`), Mark-of-the-Web, bitince bilgisayarı kapat/uyku | Otomasyon | librqbit'ten bağımsız, kendimiz |
| 11 | **Sıralı indirme / ilk-son parça önce** | Önizleme/oynatma | librqbit'te bayrak yok. `api_stream`/`FileStream` akışı parça önceliği veriyor; tam karşılık değil (belirsiz, deneme gerekir) |
| 12 | **RSS otomatik indirme** (kurallar: içermeli/içermemeli, regex, bölüm filtresi, akıllı bölüm filtresi, REPACK/PROPER) | Güçlü ama büyük iş | librqbit'ten bağımsız; feed çekme + kural motoru bizde |
| 13 | **Torrent oluşturucu** | Ara sıra kullanılır | librqbit `create_torrent` var |
| 14 | Arama eklentileri (Python `nova3`) | Python bağımlılığı, bakım yükü | Önerilmez (librqbit ile ilgisiz) |

## Yöntem ve kanıt kaynakları

- **REA `inspect_pe_resources`** (çalıştı): Evidence `ev_ea49cc79b1e117d10c8330c4fe421e1bbe69ae1ea36e2d4c6f25e5c1bca01de8`.
  30 kaynak: 2 simge grubu `IDI_ICON1`, `IDI_ICON2`, sürüm bilgisi (RT_VERSION) ve manifest (RT_MANIFEST).
  İkinci simge grubu, kayıt defterindeki `DefaultIcon = "...qbittorrent.exe",1` değeriyle uyumlu
  (dosya türü simgesi — çıkarım).
- **REA `open_binary`** çalıştı (format pe, x86_64). Ancak Ghidra'ya dayanan her çağrı
  (`binary_overview`, `search_strings`) 330 sn'lik "Ghidra startup deadline" sınırında **zaman aşımına
  uğradı** (41 MB statik Qt+libtorrent+OpenSSL ikilisinin tam otomatik analizi bitmedi; PDB de
  Ghidra'ya yüklenmedi). `execute_rizin_command` ve `inspect_with_objdump` bu Windows makinesinde
  kullanılamıyor (`ERR_REA_WINDOWS_NATIVE`).
- Bu nedenle dizgiler, ikili dosyayı **salt okunur** okuyan küçük bir Python betiğiyle çıkarıldı
  (ASCII ≥5 karakter ve UTF-16LE ≥4 karakter; PE bölüm başlıklarıyla sanal adrese çevrildi,
  image base `0x140000000`). Aşağıdaki adresler bu sanal adreslerdir; Ghidra günlüğünde geçen
  adreslerle (ör. `141ede9f0`) aynı koordinat sistemindedir. UTF-16 dizgiler Qt `QStringLiteral`
  (ayar anahtarları, JSON alanları); ASCII dizgiler çoğunlukla çeviri kaynakları/arayüz metinleri ve
  moc meta verisidir. **Not:** Bunlar statik gözlemlerdir; çalışma zamanı davranışı gözlenmedi,
  fonksiyon akışı (xref) çıkarılamadı.
- **Kayıt defteri** salt okunur sorgulandı (`reg query` / `Get-ItemProperty`).
- **librqbit 9.1.0** yetenekleri yerel cargo önbelleğindeki kaynaktan doğrulandı
  (`~/.cargo/registry/src/.../librqbit-9.1.0`, `librqbit-core-9.1.0`).

---

## 1. Magnet işleme

**Ne:** `magnet:` URI (v1 `btih`, v2 `btmh`), çıplak info-hash, HTTP(S) .torrent bağlantısı,
`.magnet` dosyaları (izlenen klasörde), WebAPI ile magnet ekleme; magnet için meta veri indirilirken
"[F] Meta veri indiriliyor" durumu; dışa aktarırken `&dn=`, `&xl=`, `&tr=`, `&ws=` ile magnet üretimi;
"Magnet bağlantısını kopyala".

**Kanıt (adres – dizgi):**
- `0x141d1e040` (UTF-16) `magnet:?xt=urn:btih:` · `0x141d1e008` `magnet:?xt=urn:btmh:1220`
- `0x141d1c160` `magnet:?` · `0x141d1c178` `xt=urn:btih:` · `0x141d1c198` `xt=urn:btmh:1220` ·
  `0x141d1c1c0` `&dn=` · `0x141d1c1d0` `&xl=` · `0x141d1c1e0` `&tr=` · `0x141d1c1f0` `&ws=` (magnet üretimi)
- `0x141d1dfc8` `[^0-9A-Fa-f]` ve `0x141d1dfe8` `[^2-7A-Za-z]` (hex ve base32 info-hash doğrulama – çıkarım)
- `0x141d19318` `Invalid Magnet URI. URI: %1. Reason: %2`
- `0x141d192f0` `*.magnet`, `0x141d19308` `.magnet`, `0x141d19340` `Magnet file too big. File: %1`,
  `0x141d19360` `Failed to open magnet file: %1` (izlenen klasörde .magnet dosyası)
- `0x141d1e140` `Redirected to magnet URI` (HTTP indirme magnet'e yönlenirse)
- `0x141d37d50` `One link per line (HTTP links, Magnet links and info-hashes are supported)`
- `0x141d4c0b0` `Downloading metadata`, `0x141d4c120` `[F] Downloading metadata`,
  `0x141d32c48` `Retrieving metadata...`
- `0x141d2e326` `copySelectedMagnetURIs`, `0x141d58570` `magnet_uri` (WebAPI alanı)
- `0x141d21df8` `application/x-bittorrent`

**librqbit:** Evet. `librqbit-core::magnet::Magnet` alanları: `id20` (v1), `id32` (v2), `trackers`,
`name`, `select_only` (`so=` yazıyor/okuyor). `AddTorrentOptions.list_only` ile meta veri alınıp dosya
listesi gösterilebilir. Magnet üretimi için `create_torrent_file.rs` içinde `as_magnet()` var.

## 2. Windows `.torrent` / `magnet:` ilişkilendirmesi

**Gözlenen kayıt defteri (kurulum programının yazdığı):**

```
HKLM\Software\Classes\qBittorrent.File.Torrent        (Default) = Torrent File
  \DefaultIcon                                         "C:\Program Files\qBittorrent\qbittorrent.exe",1
  \shell\open\command                                  "C:\Program Files\qBittorrent\qbittorrent.exe" "%1"
HKLM\Software\Classes\qBittorrent.Url.Magnet          (Default) = Magnet URI
  \DefaultIcon                                         "...\qbittorrent.exe",1
  \shell\open\command                                  "...\qbittorrent.exe" "%1"
HKLM\Software\Classes\magnet                          (Default) = URL:Magnet URI
                                                       Content Type = application/x-magnet
                                                       URL Protocol = ""
HKLM\Software\Classes\.torrent                        Content Type = application/x-bittorrent
HKLM\SOFTWARE\WOW6432Node\qBittorrent\Capabilities    ApplicationName = qBittorrent
                                                       ApplicationDescription = A BitTorrent client in Qt
  \FileAssociations   .torrent = qBittorrent.File.Torrent
  \UrlAssociations    magnet   = qBittorrent.Url.Magnet
HKLM\Software\RegisteredApplications                  qBittorrent = Software\qBittorrent\Capabilities
HKCU\...\Explorer\FileExts\.torrent\UserChoice        ProgId = qBittorrent.File.Torrent (kullanıcı seçimi)
```
(Kayıt `WOW6432Node` altında: kurulum programı 32-bit NSIS. Kaldırma kaydı:
`...\Uninstall\qBittorrent`, `DisplayVersion = 5.1.0`.)

**İkili dosyadaki kanıt:**
- `0x141d3c680` `Use qBittorrent for .torrent files`, `0x141d3c6a8` `Use qBittorrent for magnet links`,
  `0x141d3a118` `checkAssociateTorrents`, `0x141d3a130` `checkAssociateMagnetLinks`,
  `0x141d3a0c0` `groupFileAssociation`
- `0x141d3c6d0`: `To set qBittorrent as default program for .torrent files and/or Magnet links<br/>you can use Default Programs dialog from Control Panel.` (HTML içinde)
- Sınırlı negatif arama: ikili dosyada `File.Torrent`, `Url.Magnet` (ASCII ve UTF-16),
  `URL Protocol`, `Software\Classes`, `shell\open` (UTF-16) **bulunamadı**; `SHChangeNotify` içe
  aktarımı da yok. **Çıkarım:** 5.1.0 Windows sürümü ilişkilendirmeyi kendisi yazmıyor, yalnızca
  kurulumun kaydettiği Capabilities üzerinden Windows'un varsayılan uygulama ekranına güveniyor
  (Windows 10/11'de `UserChoice` karması nedeniyle uygulama tarafından zorla değiştirilemiyor).
- `0x141d158f0` `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run` ve
  `0x141d15970` `"%1" "--profile=%2" "--configuration=%3"` (Windows ile başlat).

**Bizim için:** Kurulum programımız aynı yapıyı (kendi ProgID'lerimiz + `Capabilities` +
`RegisteredApplications`) yazmalı; uygulamada "Varsayılan yap" düğmesi `ms-settings:defaultapps`
ekranını açmalı. Tek örnek (single instance) yönlendirmesi: ikinci süreç `"%1"` argümanını çalışan
örneğe iletmeli. librqbit ile ilgisi yok; tamamen yapılabilir.

## 3. Tracker yönetimi

**Ne:** Yeni indirmelere otomatik eklenen sabit tracker listesi; ayrıca **bir URL'den indirilen**
tracker listesinin otomatik eklenmesi (5.1'de yeni); torrent başına tracker ekle/düzenle/kaldır,
"tüm trackerlara yeniden duyur", tüm torrentlerden bir tracker'ı kaldırma; zaten var olan torrent
yeniden eklenince **tracker birleştirme** (özel torrentlerde engelli); tracker filtresi (yan panel);
gömülü tracker; tüm katmanlara/tüm trackerlara duyuru.

**Kanıt:**
- `0x14162b770` `BitTorrent/Session/AdditionalTrackers`, `0x14162b8b0` `BitTorrent/Session/AddTrackersEnabled`
- `0x141d10850` `BitTorrent/Session/AddTrackersFromURLEnabled`, `0x141d108b0` `BitTorrent/Session/AdditionalTrackersURL`
- `0x141d3e110` `A&utomatically append these trackers to new downloads:`
- `0x141d3e148` `Automatically append trackers from URL to new downloads:`
- `0x141d12080` `Tracker list updated`, `0x141d12098` `Failed to update tracker list. Reason: "%1"`
- `0x141d11270` `BitTorrent/MergeTrackersEnabled`, `0x141d22470` `Torrent '%1' is already in the transfer list. Do you want to merge trackers from new source?`,
  `0x141d11e38` `Trackers cannot be merged because it is a private torrent`
- `0x141d12128` `Added tracker to torrent. Torrent: "%1". Tracker: "%2"`
- `0x141d49818` `Force reannounce to selected trackers`, `0x141d49840` `Force reannounce to all trackers`
- `0x141d16fd0` `GUI/ConfirmActions/RemoveTrackerFromAllTorrents`
- `0x141d11a70` `System wake-up event detected. Re-announcing to all the trackers...`
- WebAPI: `addTrackersAction` `0x141d53f85`, `editTracker`, `removeTrackers` (UTF-16 `0x141d54...` bölgesi);
  hata metinleri `New tracker URL is invalid`, `New tracker URL already exists`, `Tracker not found`
- Ayarlar: `announce_to_all_trackers`, `announce_to_all_tiers`, `max_concurrent_http_announces`,
  `stop_tracker_timeout`, `reannounce_when_address_changed`, `enable_embedded_tracker`, `embedded_tracker_port`
- WebAPI tercih anahtarları: `add_trackers_enabled`, `add_trackers`, `add_trackers_from_url_enabled`,
  `add_trackers_url`, `add_trackers_url_list`

**librqbit:** `SessionOptions.trackers: HashSet<Url>` (oturum geneli ek trackerlar) ve
`AddTorrentOptions.trackers: Option<Vec<String>>` var → "otomatik eklenen tracker listesi" ve
"URL'den liste" (bizim indirip birleştirmemizle) **yapılabilir**. Çalışan bir torrente tracker eklemek
için açık bir `add_trackers` API'si 9.1.0 kaynağında **bulunamadı** (belirsiz; gerekirse torrenti
`forget` edip yeni trackerlarla yeniden eklemek ya da yama). Yeniden duyuru zorlama için de açık API
görmedim (`force_tracker_interval` yalnızca ekleme seçeneği).

## 4. DHT / PeX / LSD / UPnP / NAT-PMP / şifreleme / anonim mod

**Kanıt:**
- Ayar anahtarları: `0x14162bde8` `BitTorrent/Session/DHTEnabled`, `0x14162cfe0` `.../PeXEnabled`,
  `0x14162c840` `.../LSDEnabled`, `0x14162bfa0` `.../Encryption`, `0x14162bc20` `.../AnonymousModeEnabled`,
  `BitTorrent/Session/DHTBootstrapNodes`, `BitTorrent/Session/UPnPLeaseDuration`, `Preferences/WebUI/UseUPnP`
- Arayüz: `0x141d3dc20` `Enable DHT (decentralized network) to find more peers`,
  `0x141d3dcb0` `Enable Peer Exchange (PeX) to find more peers`, `0x141d3dd08` `Enable Local Peer Discovery to find more peers`,
  `0x141d3d530` `Use UPnP / NAT-PMP port forwarding from my router`, `0x141d3dd38` `Encryption mode:`,
  `0x141d3ddd9` `Require encryption: Only connect to peers with protocol encryption`
- Günlük: `0x141d11680` `Distributed Hash Table (DHT) support: %1`, `0x141d116d8` `Restart is required to toggle Peer Exchange (PeX) support`,
  `0x141d127f0` `UPnP/NAT-PMP port mapping succeeded. Message: "%1"`
- Torrent başına: `0x141d48860` `Disable DHT for this torrent`, `0x141d48880` `Disable PeX for this torrent`,
  `0x141d47f58` `Private torrent (Won't distribute on DHT network)`
- libtorrent settings_pack adları (gömülü libtorrent): `0x141f1bd70` `enable_dht`, `0x141f1bd60` `enable_lsd`,
  `0x141f1c330` `enable_upnp`, `0x141f1c340` `enable_natpmp`, `0x141f1bbf8` `dht_bootstrap_nodes`,
  `0x141f1cc60` `out_enc_policy`, `0x141f1cc70` `in_enc_policy`, `0x141f1b228` `anonymous_mode`, `0x141f1bae4` `ut_pex`
- Durum çubuğu: `0x141d46b70` `DHT: %1 nodes`

**librqbit:** `SessionOptions.dht: Option<DhtSessionConfig>` (None = DHT kapalı; `bootstrap_addrs`, `port`),
`disable_local_service_discovery` (LSD), `ListenerOptions.enable_upnp_port_forwarding` (UPnP),
`peer_id`, `client_name_and_version`, `ipv4_only`, `bind_device_name` → **evet**, ancak oturum
oluşturulurken (çalışırken değiştirmek için oturumu yeniden kurmak gerekir — qBittorrent de PeX için
yeniden başlatma istiyor). PeX (`ut_pex`) librqbit içinde uygulanmış ama kapatma seçeneği bulunamadı.
NAT-PMP, protokol şifreleme (MSE/PE) ve torrent başına DHT/PeX kapatma 9.1.0'da **bulunamadı**.
DHT düğüm sayısı için `api_dht_stats()` var.

## 5. Dosya seçimi ve öncelikler

**Ne:** Dört öncelik: İndirme / Normal / Yüksek / Azami, ayrıca "Gösterilen dosya sırasına göre";
istenmeyen dosyaları `.unwanted` klasöründe tutma; hariç tutulan dosya adı kalıpları (otomatik
"indirme" önceliği); dosya/klasör yeniden adlandırma.

**Kanıt:** `0x141d473e0` `Do not download`, `0x141d47a38` `Normal priority`, `0x141d47a48` `High priority`,
`0x141d47a58` `Maximum priority`, `0x141d47a20` `By shown file order`; `0x141d10a90` `BitTorrent/Session/UseUnwantedFolder`,
`0x141d1b080` `.unwanted`; `0x141d111c0` `BitTorrent/Session/ExcludedFileNames`,
`0x141d3d115` `Files matching any of the filters in this list will have their priority automatically set to "Do not download".`;
WebAPI `filePrioAction` `0x141d53fcd`, `renameFile`, `renameFolder`.

**librqbit:** Seçili/seçili değil: **evet** (`only_files`, `only_files_regex`, çalışırken
`Session::update_only_files`, HTTP API'de `api_torrent_action_update_only_files`). "Hariç tutulan
dosya adları" `only_files_regex` veya kendi filtremizle yapılabilir. Öncelik seviyeleri: librqbit'te
dahili bir `FilePriorities` yapısı var (`piece_tracker.rs`) ama genel (public) bir ayar API'si
**doğrulanamadı** → şimdilik yalnızca seç/seçme. Yeniden adlandırma API'si görmedim.

## 6. Sıralı indirme / ilk-son parça önce

**Kanıt:** `0x141629fb8` `Download files in sequential order`, `0x141629f90` `Download first and last pieces first`,
`0x141d32540` `Download in sequential order` (ekleme diyaloğu, `sequentialCheckBox` `0x141d320e8`),
`0x141d1bf30` `Download first and last piece first: %1, torrent: '%2'`; WebAPI
`toggleSequentialDownloadAction` `0x141d54104`, `toggleFirstLastPiecePrioAction` `0x141d54123`,
JSON alanları `seq_dl`, `f_l_piece_prio`, ekleme parametreleri `sequentialDownload`, `firstLastPiecePrio`.
libtorrent: `0x141f1f160` `sequential_download`.

**librqbit:** 9.1.0 kaynağında `sequential` kelimesi **hiç geçmiyor**. Akış (`Api::api_stream` →
`FileStream`) okunan konuma göre parçalara öncelik veriyor (`priority_pieces: self.state.streams.iter_next_pieces(...)`).
Yani "oynatırken izle" benzeri davranış elde edilebilir, ama qBittorrent'teki gibi kalıcı bir
"sıralı mod" bayrağı yok. **Belirsiz** – deneme veya librqbit'e yama gerekir.
(Not: `docs/TORRENT_API.md` içindeki `sequential` alanı bu nedenle şimdilik garanti edilemez.)

## 7. Oran ve seed süresi limitleri

**Ne:** Global ve torrent başına: oran, toplam seed süresi (dk), **etkin olmayan** seed süresi (dk);
eylem: Torrenti durdur / Kaldır / Kaldır + içerik / Süper seed aç.

**Kanıt:** `0x14162c230` `BitTorrent/Session/GlobalMaxRatio`, `0x141d10910` `.../GlobalMaxSeedingMinutes`,
`0x141d10970` `.../GlobalMaxInactiveSeedingMinutes`, `0x14162e180` `.../ShareLimitAction`;
arayüz `0x141d3e040` `When ratio reaches`, `0x141d3e058` `When total seeding time reaches`,
`0x141d3e078` `When inactive seeding time reaches`, `0x141d3e0a8` `Stop torrent`, `0x141d3e0b8` `Remove torrent`,
`0x141d3e0c8` `Remove torrent and its files`, `0x141d3e0e8` `Enable super seeding for torrent`;
günlük `0x141d11c10` `Torrent reached the share ratio limit.`, `0x141d11c60` `Torrent reached the inactive seeding time limit.`;
WebAPI `setShareLimitsAction` `0x141d5402e`, parametreler `ratioLimit`, `seedingTimeLimit`,
`inactiveSeedingTimeLimit`, `shareLimitAction`; özgeçmiş verisi `ratio_limit`, `seeding_time_limit`,
`inactive_seeding_time_limit`, `share_limit_action` (`0x141d1a310`–`0x141d1a388`).

**librqbit:** Yerleşik değil. `ManagedTorrent::stats()` (indirilen/yüklenen bayt) ile oranı ve kendi
zaman damgalarımızla seed süresini hesaplayıp `pause`/`delete(…, delete_files)` çağırarak **yapılabilir**.
"Etkin olmayan süre" için yükleme hızını izlemek gerekir. Süper seed: librqbit'te yok.

## 8. Hız limitleri ve alternatif hız zamanlayıcısı

**Kanıt:** `BitTorrent/Session/GlobalDLSpeedLimit`, `.../GlobalUPSpeedLimit`,
`0x14162b950` `.../AlternativeGlobalDLSpeedLimit`, `0x14162ba10` `.../AlternativeGlobalUPSpeedLimit`,
`0x14162d6d0` `.../UseAlternativeGlobalSpeedLimit`, `0x14162bcc0` `.../BandwidthSchedulerEnabled`,
`0x14162bd20` `Preferences/Scheduler/Enabled`, `0x141d15de0` `Preferences/Scheduler/start_time`,
`0x141d15e28` `.../end_time`, `0x14162b1b8` `Preferences/Scheduler/days`; arayüz `0x141d3daa8` `Alternative Rate Limits`,
`0x141d3db38` `Every day`, `0x141d3db48` `Weekdays`, `0x141d3db58` `Weekends`,
`0x141d3dba8` `Apply rate limit to transport overhead`, `0x141d3dbd0` `Apply rate limit to peers on LAN`,
`0x141d46cf8` `Click to switch to alternative speed limits`; WebAPI `toggleSpeedLimitsModeAction` `0x141d5287e`,
`setDownloadLimit`, `setUploadLimit`; tercih alanları `alt_dl_limit`, `scheduler_enabled`,
`schedule_from_hour`, `schedule_from_min`, `schedule_to_hour`, `schedule_to_min`, `scheduler_days`, `limit_utp_rate`, `limit_lan_peers`.

**librqbit:** `SessionOptions.ratelimits: LimitsConfig { upload_bps, download_bps }`, `Session.ratelimits`
(public) üzerinde `set_upload_bps` / `set_download_bps` (`limits.rs` satır 77/81) → global limit
çalışırken değiştirilebilir; alternatif hız + zamanlayıcı bizim zamanlayıcımızla **kolay**.
Torrent başına limit yalnızca `AddTorrentOptions.ratelimits` ile eklerken; çalışırken değiştirmek
için açık API bulamadım (belirsiz). LAN/ek yük ayrımı yok.

## 9. Kuyruk sistemi

**Kanıt:** `0x14162d1b0` `BitTorrent/Session/QueueingSystemEnabled`, `0x14162c8c0` `.../MaxActiveDownloads`,
`0x14162ca00` `.../MaxActiveUploads`, `0x14162c960` `.../MaxActiveTorrents`, `0x141d10c50` `.../MaxActiveCheckingTorrents`,
`0x14162c400` `.../IgnoreSlowTorrentsForQueueing`, `0x141d10300` `.../SlowTorrentsDownloadRate`,
`0x141d10360` `.../SlowTorrentsUploadRate`, `0x141d103c0` `.../SlowTorrentsInactivityTimer`,
`0x141d109e0` `.../AddTorrentToTopOfQueue`; arayüz `0x141d2f650` `Top of Queue`, `0x141d2f620` `Bottom of Queue`,
`0x141d2f6a8` `Move Up Queue`, `0x141d2f680` `Move Down Queue`; WebAPI `topPrio`, `bottomPrio`,
`increasePrio`, `decreasePrio`, `setForceStartAction` `0x141d540f0` (zorla başlat kuyruğu atlar);
durum adları `queuedDL`, `queuedUP`, `forcedDL`, `forcedUP`, `checkingResumeData`, `moving`.

**librqbit:** Yok. Kendi kuyruk yöneticimiz (sıra numarası + "zorla başlat" bayrağı + yavaş torrent
eşiği) `pause`/`unpause` ile **yapılabilir**; `Session::concurrent_init_limit` yalnızca eşzamanlı
başlatmayı (denetimi) sınırlar.

## 10. Kategoriler, etiketler ve kayıt yolu kuralları

**Ne:** Kategori = kayıt yolu (+ isteğe bağlı indirme yolu); alt kategoriler (`a/b`); etiketler;
Otomatik Torrent Yönetimi (TMM): yol kategoriye göre belirlenir, kategori/varsayılan yol değişince
TMM'yi kapatma tetikleyicileri; tamamlanmamışlar için ayrı geçici yol; `.!qB` uzantısı.

**Kanıt:** `0x141d0de78` `categories.json`, `0x141d124a8` `BitTorrent/Session/Categories`,
`0x141d10d50` `BitTorrent/Session/Tags`, `0x141d10d90` `.../SubcategoriesEnabled`,
`0x141d10e40` `.../DisableAutoTMMByDefault`, `BitTorrent/Session/DisableAutoTMMTriggers/CategoryChanged|DefaultSavePathChanged|CategorySavePathChanged`,
`0x14162d458` `.../TempPath`, `0x14162d4d0` `.../TempPathEnabled`, `0x14162b6a0` `.../AddExtensionToIncompleteFiles`,
`0x141d1b070` `.!qB`, `0x141d3cc98` `Append .!qB extension to incomplete files`;
arayüz `0x141d32398` `Torrent Management Mode:`, `0x141d323d0` `Automatic mode means that various torrent properties(eg save path) will be decided by the associated category`,
`0x141d32448` `Use another path for incomplete torrent`, `0x141d324b0` `Set as default category`;
WebAPI `createCategoryAction` `0x141d53ec4`, `editCategory`, `removeCategories`, `addTags`, `createTags`,
`setAutoManagementAction` `0x141d540c2`, `setLocation`, `setSavePath`, `setDownloadPath`;
günlük `0x141d119b0` `Detected mismatch between the save paths of the recovered category ... switched to Manual mode.`

**librqbit:** Kategori/etiket mantığı tamamen bizde (zaten `category`, `folder` alanlarımız var).
`AddTorrentOptions.output_folder` / `sub_folder` ile yol verilir. Tamamlanınca geçici yoldan taşıma
ve `.!qB` uzantısı için librqbit'te taşıma/yeniden adlandırma API'si **doğrulanamadı**; özel
`storage_factory` (`BoxStorageFactory`) ile mümkün olabilir (belirsiz).

## 11. "Torrent ekle" diyaloğu seçenekleri

**Kanıt (arayüz metinleri):** `0x141d32440` `Save at`, `0x141d32470` `Remember last used save path`,
`0x141d32518` `Stop condition:` (`0x141d32b60` `Metadata received`, `0x141d32ab8` `Files checked`),
`0x141d32528` `Add to top of queue`, `0x141d32540` `Download in sequential order`,
`0x14162a030` `Skip hash check`, `0x141d32600` `Content layout:` (`0x141d32610` `Original`,
`0x141d32620` `Create subfolder`, `0x141d32638` `Don't create subfolder`), `0x141d326b8` `Never show again`,
`0x141d325e0` `Do not delete .torrent file`, `0x141d326d0` `Save as .torrent file...`,
`0x141d32678` `Info hash v1:`, `0x141d32688` `Info hash v2:`, `0x141d32c60` `%1 (Free space on disk: %2)`,
`0x141d32af0` `Torrents that have metadata initially will be added as stopped.`,
`0x141d17880` `AddNewTorrentDialog/SavePathHistoryLength`, `0x141d178d8` `AddNewTorrentDialog/Attached`.
WebAPI `torrents/add` parametreleri (UTF-16, `0x141d54...`–`0x141d58...`): `urls`, `savepath`, `downloadPath`,
`useDownloadPath`, `category`/`tags`, `upLimit`, `dlLimit`, `ratioLimit`, `seedingTimeLimit`,
`inactiveSeedingTimeLimit`, `shareLimitAction`, `autoTMM`, `stopCondition`, `contentLayout`,
`sequentialDownload`, `firstLastPiecePrio`, `forced`, `addToTopOfQueue`; özgeçmiş parametreleri
`skip_checking`, `use_auto_tmm`, `add_to_top_of_queue`, `upload_limit`, `download_limit` (`0x141d1f520`–`0x141d1f5d0`).

**librqbit:** `paused`, `only_files`, `output_folder`, `sub_folder`, `trackers`, `ratelimits`,
`list_only` (önizleme), `overwrite` (mevcut dosyaların üzerine — "hash denetimini atla"nın tam
karşılığı değil) → çoğu **evet**. Durdurma koşulu: `wait_until_initialized()` sonrası `pause` ile
"Dosyalar denetlendi", meta veri gelince `pause` ile "Meta veri alındı" kendimiz yaparız.
"Hash denetimini atla" için librqbit'te açık seçenek bulamadım (`fastresume` farklı amaçlı).

## 12. RSS otomatik indirme

**Kanıt:** `0x141d17970` `download_rules.json`, `0x141d17db0` `feeds.json`, `0x141d17d90` `rss/articles`;
kural alanları `0x141d1ec78` `useRegex`, `0x141d1ec90` `mustContain`, `0x141d1eca8` `mustNotContain`,
`0x141d1ecc8` `episodeFilter`, `0x141d1ece8` `affectedFeeds`, `0x141d1ed08` `lastMatch`,
`0x141d1ed20` `ignoreDays`, `0x141d1ed38` `smartFilter`, `0x141d1ed50` `previouslyMatchedEpisodes`,
`0x141d1ed88` `savePath`, `0x141d1eda0` `assignedCategory`, `0x141d1edc8` `addPaused`, `0x141d1ee10` `torrentParams`;
bölüm regex'leri `0x141d1ee60` `\bs0?(\d{1,4})[ -_\.]?e(0?\d{1,4})(?:\D|\b)`, `0x141d1eec0` `\b(\d{1,4})x(0?\d{1,4})(?:\D|\b)`,
`0x141d17c20` `(\d{4}[.\-]\d{1,2}[.\-]\d{1,2})` (tarih biçimli bölüm), `0x141d1ef68` `REPACK`, `0x141d1ef78` `PROPER`;
ayarlar `0x141d17aa0` `RSS/AutoDownloader/EnableProcessing`, `RSS/AutoDownloader/SmartEpisodeFilter`,
`RSS/AutoDownloader/DownloadRepacks`, `RSS/Session/RefreshInterval`, `RSS/Session/FetchDelay`,
`RSS/Session/MaxArticlesPerFeed`; arayüz `0x141d42e20` `Use Regular Expressions`, `0x141d42e60` `Episode Filter:`,
`0x141d42f58` `Ignore Subsequent Matches for (0 to Disable)`, `0x141d42fa8` `Apply Rule to Feeds:`;
WebAPI `addFeedAction`, `setRuleAction` `0x141d52ccd`, `matchingArticlesAction` `0x141d52d09`, `markAsReadAction`.

**Bizim için:** librqbit'ten bağımsız. RSS/Atom çekme (zaten HTTP istemcimiz var) + kural motoru +
JSON kalıcılık. Orta-büyük iş; 2. dalga özellik.

## 13. IP filtresi

**Kanıt:** `0x14162c740` `BitTorrent/Session/IPFilter`, `0x14162c7b0` `.../IPFilteringEnabled`,
`0x14162d620` `.../TrackerFilteringEnabled`; desteklenen uzantılar `0x141d1b338` `.p2p`, `0x141d1b348` `.p2b`,
`0x141d1b358` `.dat`; ayrıştırma hataları `0x141d1b138` `IP filter line %1 is malformed.`,
`0x141d1b200` `... One IP is IPv4 and the other is IPv6!`; `0x141d125c0` `Successfully parsed the IP filter file. Number of rules applied: %1`;
`0x141d3da38` `Manually banned IP addresses...`, `banned_IPs`; `0x141d12828` `this peer was blocked. Reason: IP filter.`;
ayrıca `0x141d12918` `this peer was blocked. Reason: privileged port (80).` (`BlockPeersOnPrivilegedPorts`).

**librqbit:** `SessionOptions.blocklist_url` / `allowlist_url` → `IpRanges::load_from_url` (`file://`
destekli). Biçim: satır başına `ad:başlangıçIP-bitişIP` (P2P metin), `#` yorum. **Evet**, ancak
oturum açılırken bir kez yükleniyor. eMule `.dat` (`başlangıç - bitiş , seviye , açıklama`) ve ikili
`.p2b` için kendi dönüştürücümüz gerekir. Elle yasaklı IP'ler: P2P biçimine yazıp aynı yoldan
verebiliriz.

## 14. Arama eklentileri

**Kanıt:** `0x141d18690` `https://searchplugins.qbittorrent.org/nova3/engines/`, `0x141d18a50` `:/searchengine/nova3`,
`0x141d18ad8` `nova2.py`, `0x141d18af0` `nova2dl.py`, `0x141d18b58` `--capabilities`, `0x141d18ca0` `#VERSION:`;
kategoriler `anime`, `books`, `games`, `movies`, `music`, `pictures`, `software`;
Python arama `0x141d1f238` `SOFTWARE\Python\PythonCore`; `0x141d301e0` `Python is required to use the search engine but it does not seem to be installed.`;
Python kurucusu doğrulama `0x141d30700` `Failed SHA3-512 hash check for Python installer...`;
WebAPI `installPluginAction` `0x141d51dcd`, `enablePlugin`, `updatePlugins`, sonuç alanları `fileName`, `fileUrl`,
`fileSize`, `nbSeeders`, `nbLeechers`, `engineName`, `siteUrl`, `descrLink`.

**Bizim için:** Python bağımlılığı ve üçüncü taraf site kazıyıcıları — **önermiyorum**. İleride
yalnızca "sonuç biçimi" (yukarıdaki alanlar) fikri alınabilir.

## 15. Diğer dikkat çekenler

- **İzlenen klasörler:** `0x141d18da0` `watched_folders.json`, `0x141d18dd0` `add_torrent_params`,
  `0x141d18df8` `recursive`, `0x141d193a8` `.qbt_rejected` (eklenemeyen dosya yeniden adlandırılır),
  `0x141d3d070` `Automatically add torrents from:`; .torrent'i ekledikten sonra silme
  (`0x141d3cb60` `De&lete .torrent files afterwards `) ve dışa aktarma klasörleri
  (`0x141d3d028` `Copy .torrent files to:`, `0x141d3d040` `Copy .torrent files for finished downloads to:`).
- **Torrent içinde .torrent (özyinelemeli):** `0x141629520` `The torrent '%1' contains .torrent files, do you want to proceed with their downloads?`
- **Harici program:** `0x141d16858` `AutoRun/OnTorrentAdded/Program`, `0x141d168b8` `AutoRun/program`;
  yer tutucular `%N` ad, `%L` kategori, `%G` etiketler, `%F` içerik yolu, `%R` kök yol, `%D` kayıt yolu,
  `%C` dosya sayısı, `%Z` boyut, `%T` tracker, `%I`/`%J` v1/v2 hash, `%K` torrent kimliği (`0x141d3f2f0`–`0x141d3f530`).
- **Mark-of-the-Web:** `0x141d16d20` `Preferences/Advanced/markOfTheWeb`, `0x141d19eb0` `:Zone.Identifier`,
  `0x141d19ef8` `HostUrl=%1` — indirilen dosyalara ADS yazar. Bizim indirme yöneticisinde de değerli.
- **Güç yönetimi:** `0x141d15810` `Preferences/General/PreventFromSuspendWhenDownloading`,
  `0x141d16910` `Preferences/Downloads/AutoShutDownOnCompletion`, `0x141d19e30` `SeShutdownPrivilege`.
- **Güvenlik sınırları:** `0x141d155f0` `BitTorrent/TorrentFileSizeLimit`, `BdecodeDepthLimit`,
  `BdecodeTokenLimit`, `SSRFMitigation`, `ValidateHTTPSTrackerCertificate`.
- **Özgeçmiş verisi SQLite'ta (isteğe bağlı):** `0x141d11210` `BitTorrent/Session/ResumeDataStorageType`,
  `0x141d1ad68` `PRAGMA journal_mode = WAL;`, alanlar `torrent_id`, `queue_position`, `tags`,
  `target_save_path`, `download_path`, `content_layout`, `ratio_limit`, `stop_condition`, `libtorrent_resume_data`,
  `metadata`; eski biçim `^([A-Fa-f0-9]{40})\.fastresume$`. librqbit: `SessionOptions.persistence` + `fastresume` var.
- **Kopya torrent algılama:** `0x141d11dc0` `Detected an attempt to add a duplicate torrent. Existing torrent: %1. Result: %2`.
- **Torrent oluşturucu:** WebAPI `torrentcreator` kapsamı, `addTask`, alanlar `pieceSize`, `private`,
  `optimizeAlignment`, `paddedFileSizeLimit`, `format`, `urlSeeds`; librqbit `create_torrent` var.
- **Web seed (HTTP kaynakları):** `0x141d41a48` `Add web seed`, `0x141d41d28` `HTTP Sources`, WebAPI
  `addWebSeedsAction` `0x141d53e06`. librqbit'te web seed desteği görmedim (belirsiz).
- **Önizleme:** `PreviewSelectDialog`, `0x141d3c318` `Preview file, otherwise open destination folder`;
  `0x141d19648` `video` ve uzantı listesi `.MKV`, `.MP4`, `.AVI` ... (`0x141d19658`–`0x141d198c0`).
  librqbit `api_stream` + `torrent_file_mime_type` ile tamamlanmamış dosyayı bile oynatmak mümkün.
- **I2P:** `0x141d112b0` `BitTorrent/Session/I2P/Enabled` (librqbit'te yok).
- **IP coğrafi konum:** `0x141d13460` `IP geolocation database loaded. Type: %1. Build time: %2.` (eş ülke bayrakları).
- **E-posta bildirimi** ve **DynDNS** (`Preferences/MailNotification/*`, `members.dyndns.org`, `dynupdate.no-ip.com`) — bizim için gereksiz.

## 16. WebAPI yüzeyi (fikir için)

Yönlendirme regex'i: `0x141d54770` (UTF-16) `^/api/v2/(?<scope>[A-Za-z_][A-Za-z_0-9]*)/(?<action>[A-Za-z_][A-Za-z_0-9]*)$`.
Denetleyiciler (moc): `AuthController`, `AppController`, `TorrentsController`, `TransferController`,
`SyncController`, `RSSController`, `SearchController`, `LogController`, `TorrentCreatorController`
(`0x141d51d58`–`0x141d53dac`). Eylem sloları `<ad>Action` biçiminde (ör. `addAction` `0x141d53f6e`,
`maindataAction` `0x141d5267a`, `pieceStatesAction` `0x141d53e5d`, `addPeersAction` `0x141d53fbe`).
`sync/maindata` artımlı güncelleme (`full_update`, `_removed`, `server_state`) — bizim `/api/list` için
"yalnızca değişenleri gönder" fikri olarak değerli. Güvenlik başlıkları da gömülü: CSRF/Clickjacking
koruması, `default-src 'self'; ...` CSP, `nosniff`, `SAMEORIGIN` değerleri (`0x141d54...` bölgesi).

## librqbit 9.1.0 uygunluk özeti (doğrulanmış)

| Yetenek | Durum | Kaynak |
|---|---|---|
| Magnet v1/v2, `tr`, `dn`, `so=` | Var | `librqbit-core/src/magnet.rs` (`Magnet { id20, id32, trackers, name, select_only }`) |
| Dosya seçimi (ekle + çalışırken) | Var | `AddTorrentOptions.only_files/only_files_regex`, `Session::update_only_files` |
| Duraklat / devam / sil (+dosyalar) | Var | `Session::pause/unpause/delete(id, delete_files)` |
| Global hız limiti (çalışırken) | Var | `LimitsConfig`, `Limits::set_upload_bps/set_download_bps` |
| Torrent başına hız limiti | Yalnız eklerken | `AddTorrentOptions.ratelimits` |
| Ek tracker (oturum geneli / ekleme) | Var | `SessionOptions.trackers`, `AddTorrentOptions.trackers` |
| Çalışan torrente tracker ekleme | Bulunamadı | — |
| DHT aç/kapa, bootstrap, port | Var (oturum açılışı) | `SessionOptions.dht: Option<DhtSessionConfig>` |
| LSD aç/kapa | Var | `disable_local_service_discovery` |
| UPnP | Var | `ListenerOptions.enable_upnp_port_forwarding` |
| NAT-PMP, şifreleme, PeX kapatma | Bulunamadı | — |
| IP engelleme (P2P metin) | Var (oturum açılışı) | `blocklist_url`/`allowlist_url`, `IpRanges::load_from_url` (`file://`) |
| Sıralı indirme / ilk-son parça | Bayrak yok; akış önceliği var | `api_stream` → `FileStream` |
| Dosya öncelik seviyeleri | Dahili, public değil (belirsiz) | `piece_tracker.rs` `FilePriorities` |
| Oran/süre limitleri, kuyruk, süper seed | Yok → kendi katmanımız (süper seed hariç) | — |
| Kalıcılık / hızlı devam | Var | `SessionOptions.persistence`, `fastresume` |
| Torrent oluşturma | Var | `create_torrent_file.rs::create_torrent` |
| İstemci adı/peer id | Var | `client_name_and_version`, `peer_id` |

## Açık kalanlar / sınırlar

- REA'nın Ghidra sağlayıcısı bu 41 MB ikili için zaman aşımına uğradığından **fonksiyon düzeyi**
  kanıt (çapraz referans, sözde kod) yok; tüm ikili kanıtlar dizgi/ayar adı/meta veri düzeyindedir.
  Ör. "5.1.0 ilişkilendirmeyi kendisi yazmıyor" sonucu sınırlı negatif aramaya dayanan bir **çıkarımdır**.
- Çalışma zamanı gözlemi yapılmadı (qBittorrent çalıştırılmadı).
- librqbit için "bulunamadı" denilen maddeler 9.1.0 kaynağında anahtar kelime aramasıyla sınırlıdır;
  dahili (`pub(crate)`) yapılar üzerinden yama ile mümkün olabilir.
