# Torrent desteği — API sözleşmesi (arka uç, arayüz ve eklenti arasında)

Yerel API: `http://127.0.0.1:52931/api/<ad>`. GET uçları herkese açık (Host denetimi var); POST uçlarının
çoğu yalnızca uygulamanın kendi penceresinden (`Origin: http://127.0.0.1:52931`) çağrılabilir.
**Eklentinin çağırabildiği** POST uçları: `add`, `formats`, `isvideo`, `show`, `pair`, `resume`, `stop`,
`stopall`, `refresh`, **`torrentadd`**. Diğer tüm yeni torrent uçları yalnızca uygulama penceresi içindir.

## Öğe (GET /api/list → items[])

Mevcut alanlar aynen kalır (`id, kind, url, fileName, path, size, downloaded, speed, eta, status, error,
added, lastTry, description, referer, parentPage, folder, category, targetFolder, connections ...`).

Torrent öğelerinde:
- `kind: "torrent"`
- `url`: magnet bağlantısı ya da .torrent adresi (dosyadan eklendiyse boş olabilir)
- `fileName`: torrentin adı (meta veri gelmeden önce magnet'teki `dn` ya da info hash)
- `size`: seçili dosyaların toplam boyutu, `downloaded`: indirilen bayt, `speed`: indirme hızı (B/s), `eta`: saniye
- `status`: `confirm` (onay bekliyor) · `queued` · `starting` (meta veri alınıyor) · `downloading` ·
  `seeding` (tamamlandı, paylaşılıyor) · `complete` (tamamlandı, paylaşım durdu) · `paused` · `error`
- `path`: torrentin kayıt klasörü içindeki kökü (tek dosyalıysa dosya, çok dosyalıysa klasör)
- `torrent` nesnesi:
  ```json
  {
    "infoHash": "40 hex", "metadata": true,
    "peers": 12, "seeds": 0,            // bağlı eş sayısı (seeds bilinmiyorsa 0)
    "uploaded": 123, "upSpeed": 0, "ratio": 0.05,
    "pieces": 1200, "piecesHave": 600,
    "files": [{ "index": 0, "name": "klasör/dosya.mkv", "size": 1, "done": 0, "selected": true }],
    "trackers": ["udp://..."],
    "sequential": false
  }
  ```

## POST uçları

| Uç | Gövde | Yanıt | Kim |
|---|---|---|---|
| `torrentadd` | `{ source?: "magnet:..." \| "https://.../x.torrent", fileB64?: "<.torrent base64>", folder?, trackers?: [..], onlyFiles?: [idx], paused?: bool, ask?: bool, referer?, cookies? }` | `{ id }` | uygulama + eklenti (eklentiden gelen her zaman `ask: true` sayılır) |
| `torrentinfo` | `{ id }` **ya da** `{ source }` / `{ fileB64 }` | `{ name, infoHash, size, files: [{index,name,size}], trackers: [..] }` (magnet için meta veri en çok 60 sn beklenir) | uygulama |
| `torrentconfirm` | `{ id, folder?, onlyFiles?: [idx], trackers?: [..], start: bool }` | `{ ok }` | uygulama |
| `torrentfiles` | `{ id, onlyFiles: [idx] }` | `{ ok }` | uygulama |
| `torrenttrackers` | `{ id, add: ["udp://..."] }` | `{ ok }` ya da `{ error }` | uygulama |
| `torrentoptions` | `{ id, sequential?: bool }` | `{ ok }` | uygulama |
| `resume` / `stop` / `remove` (`deleteFile`) | mevcut | mevcut | torrentlerde de çalışır |
| `open` (`folder: true`) | mevcut | | torrentlerde de çalışır |

`ask: true` ile gelen torrent `status: "confirm"` olarak listeye girer; arayüz bunu görünce torrent onay
penceresini açar (`torrentinfo {id}` → dosya listesi → `torrentconfirm`), iptalde `remove`.

## Ayarlar (GET/POST /api/settings) — yeni alanlar

| Alan | Tür | Varsayılan | Anlam |
|---|---|---|---|
| `torrentPort` | u16 | 6881 | dinleme portu (0 = rastgele) |
| `torrentDht` | bool | true | DHT |
| `torrentUpnp` | bool | true | UPnP port yönlendirme |
| `torrentUpLimit` | u64 KB/s | 0 | yükleme sınırı (0 = sınırsız) |
| `seedRatio` | f64 | 0 | bu orana ulaşınca paylaşımı durdur (0 = bitince hemen durdur, -1 = sınırsız) |
| `updateTrackers` | bool | true | çalışan tracker listesini günde bir internetten al |
| `torrentPeers` | u32 | 300 | torrent başına en çok eş |
| `extraTrackers` | string (satır başına bir) | birkaç genel tracker | her torrente eklenecek trackerlar |
| `autoExtraTrackers` | bool | true | yukarıdakileri otomatik ekle |
| `torrentFolder` | string | "" | boşsa ana klasör + "Torrentler" kategorisi |

Kategoriler listesine varsayılan olarak `{ key: "Torrent", name: "Torrentler", folder: "Torrentler", exts: "torrent" }`
eklenir; torrent öğelerinin `category` alanı `"Torrent"` olur.

## Windows tümleşmesi
- `magnet:` protokolü ve `.torrent` uzantısı `DownloadManager.exe "%1"` ile açılır (HKCU\Software\Classes).
  Program çalışıyorsa argüman çalışan örneğe `torrentadd {ask:true}` olarak iletilir.

## Arka uç uygulama notları (sözleşmeye ekler ve netleştirmeler)

Yukarıdaki alanların hepsi aynen uygulandı; aşağıdakiler ek bilgi ya da belirsiz noktaların nasıl çözüldüğüdür.

**Öğe**
- `torrent` nesnesinde ek alan: `private` (bool, özel torrent: DHT ve ek tracker kullanılmaz).
- `torrent.files` dolgu (padding, BEP 47) dosyalarını içermez; `index` her zaman torrentteki gerçek dosya
  numarasıdır (`onlyFiles` bununla çalışır). `done` o dosyanın indirilmiş baytıdır.
- `size`/`downloaded` seçili dosyaların toplamıdır (dosya bazında sayılır). `seeds` bağlı tam kopyalı eş sayısı.
- `torrent.trackers` torrentin duyurulduğu tüm trackerlardır (kendi + magnet `tr=` + eklenenler + ek trackerlar).
- Program açılırken önceden çalışan (`downloading`/`seeding`/`starting`/`queued`) torrentler `queued` görünür ve
  motor açılınca kendiliğinden sürer (doğrulanmış parçalar diskte tutulur, dosyalar yeniden denetlenmez).
- `complete` bir torrent `resume` edilirse paylaşım oranı sınırı olmadan paylaşır (`seeding`), `stop` edilene dek.
- `paused: true` ile eklenen magnet, sürdürülene kadar ağa çıkmaz (meta veri yok: `size` 0, `metadata: false`).
- Başlamış bir torrentte `rename` ve `move` hata döndürür; `organize` torrentleri atlar.
- Seçilmeyen dosyalar diskte seyrek (sparse, yer kaplamayan) yer tutucular olarak görünebilir (librqbit davranışı);
  `remove` + `deleteFile` bunları da siler.

**Uçlar**
- `torrentadd`: `.torrent` adresi hemen indirilir (en çok 45 sn; `referer`/`cookies` gönderilir), indirilemezse
  `{ error }` döner. Aynı torrent (aynı info hash) listede varsa yeni öğe açılmaz, **var olan öğenin `id`'si** döner
  (yeni trackerlar özel olmayan torrente eklenir). `ask: true` her zaman `confirm` demektir (`askBefore` ayarına
  bakılmaz). `ask` ile eklenen magnet için meta veri hemen arka planda aranır.
- `torrentinfo` yanıtında ek alan `private`; `trackers` kullanılacak tam listedir (ek trackerlar dahil).
- `torrentconfirm`'deki `trackers` mevcut listeye **eklenir** (yerine geçmez).
- `torrentfiles`: boş liste reddedilir; torrent dosyaları denetlenirken (`starting`) hata döner, biraz sonra
  yeniden denenmelidir. Tamamlanmış (`complete`) bir torrente eksik dosya seçilirse indirme kendiliğinden sürer.
- `torrenttrackers`: yalnızca `udp://`, `http://`, `https://` (librqbit `wss://` WebTorrent trackerlarını
  desteklemez; böyle bir adres `{ error }` döndürür). Çalışan torrent motorda yeniden eklenir (kısa süre `starting`),
  indirilmiş parçalar korunur.
- `torrentoptions { sequential }` gerçekten uygulanır: ilk bitmemiş seçili dosyanın ilk eksik parçasından itibaren
  ~32 MB öncelikli indirilir (librqbit akış önceliği).
- Ek uç `GET /api/torrentstatus` → `{ running, port, dht, upnp, error, listTrackers, listAge }` (motor yalnızca ilk torrentte açılır).
- Ek uç `POST /api/updatetrackers` → `{ count }`: tracker listesini (ngosang/trackerslist, `trackers_best.txt`) hemen alır.
- `POST /api/item {id}` → tek öğe (HTTP için `parts` ile); `POST /api/progress {id}` → indirme penceresini açar.

**Ayarlar**
- `torrentPort`/`torrentDht`/`torrentUpnp` değişince motor yeniden başlatılır (torrentler sürer). Port doluysa
  rastgele bir port kullanılır (`torrentstatus.port`).
- `torrentUpLimit` ve mevcut `speedLimit` (KB/s) torrentlere anında uygulanır; `speedLimit` torrent indirmelerini de
  sınırlar (HTTP indirmelerinden ayrı bir kova).
- `extraTrackers`/`autoExtraTrackers` yeni eklenen (ve trackerı değişen) torrentlere uygulanır; özel torrentlere asla.
- `torrentFolder` var olan bir klasör ya da boş olmalı; değilse yok sayılır. `seedRatio` < 0 → -1.
- Torrentler `maxActive` kuyruğunu kullanmaz (paylaşım yapan torrentler yer tutmasın diye).

**Windows**
- ProgID'ler: `DownloadManager.Torrent` (.torrent) ve `DownloadManager.Magnet` (magnet:); "Birlikte aç" kayıtları ve
  "Varsayılan uygulamalar" için `HKCU\Software\DownloadManager\Capabilities` + `HKCU\Software\RegisteredApplications`
  her açılışta güncellenir. Varsayılan işleyici yalnızca başka (var olan) bir program sahiplenmemişse alınır; o
  programın exe'si silinmişse (kaldırılmışsa) alınır. Kullanıcının Windows'taki seçimi (UserChoice) her zaman geçerlidir.
  `\target\` altındaki geliştirme derlemeleri kayıt yapmaz.
- Kaldırıcı şu anahtarları silmeli: `HKCU\Software\Classes\DownloadManager.Torrent`,
  `HKCU\Software\Classes\DownloadManager.Magnet`, `HKCU\Software\Classes\magnet` (komutu DownloadManager.exe ise),
  `HKCU\Software\Classes\.torrent` varsayılan değeri (DownloadManager.Torrent ise) ve `OpenWithProgids` girdileri,
  `HKCU\Software\DownloadManager`, `HKCU\Software\RegisteredApplications\DownloadManager`.
- Motor verisi: `%APPDATA%\DownloadManager\torrents\` (`<infohash>.torrent` kopyaları, `session\`, `dht.json`).
