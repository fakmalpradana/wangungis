# Glosarium istilah UI

Istilah inti untuk 14 terjemahan WangunGIS. Daftar ini disusun Claude (Opus) pada 2026-11-25 sebagai draf mesin. Penutur asli yang juga engineer sipil atau arsitek diminta meninjaunya lewat format umpan balik beta. Bila ada koreksi, ubah glosarium ini dulu, lalu katalognya.

## Aturan untuk semua bahasa
- **Tetap seperti aslinya, tidak diterjemahkan:**
  - Nama tool **Push/Pull** dan **Follow Me**, serta tampilan **Iso**.
  - Huruf shortcut di dalam kurung, seperti `(P)` atau `(Space)`. `Cmd/Ctrl` dan nama tombol `Esc`, `Shift`, `Enter` juga tetap.
  - Nama format dan ekstensi berkas (`.hew`, `.wangun`, `.las`, `.laz`, `.obj`), EPSG, LAS, LAZ, satuan (`m`, `mm`, `ft`), contoh ketikan (`5;4`, `30d`, `x10`, `/5`, `8s`), dan placeholder `{0}`, `{1}`.
  - Nama-nama di atas boleh diberi padanan dalam kurung bila perlu, misalnya `Push/Pull (押し出し)`. Cukup pada tooltip, bukan pada label pendek.
- **Gaya bahasa:** UI ringkas, sopan, dan netral. Pakai bentuk perintah yang lazim di perangkat lunak bahasa itu, misalnya bentuk kamus atau suru di Jepang, 하세요/합니다 di Korea, imperatif di Eropa, dan `कृपया` dihindari di Hindi.
- **Kata yang tidak ada di daftar:** pakai istilah CAD atau BIM yang lazim di bahasa itu. Jangan menyalin istilah merek perangkat lunak lain.
- **Arab:** tulis teks Arab biasa. Tata letak tetap kiri-ke-kanan (lihat `SPEC.md`).

## Istilah inti
Urutan kolom: id | en | zh-Hans | zh-Hant | ja | ko | ar | es | pt-BR | fr | de | ru | tr | vi | th | hi

| id | en | zh-Hans | zh-Hant | ja | ko | ar | es | pt-BR | fr | de | ru | tr | vi | th | hi |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| bidang potong | section plane | 剖切面 | 剖切面 | 断面 | 단면 | مستوى القطع | plano de sección | plano de corte | plan de coupe | Schnittebene | секущая плоскость | kesit düzlemi | mặt phẳng cắt | ระนาบตัด | सेक्शन तल |
| face | face | 面 | 面 | 面 | 면 | وجه | cara | face | face | Fläche | грань | yüz | mặt | หน้า | फलक |
| tepi | edge | 边 | 邊 | エッジ | 모서리 | حافة | arista | aresta | arête | Kante | ребро | kenar | cạnh | ขอบ | किनारा |
| titik ujung | endpoint | 端点 | 端點 | 端点 | 끝점 | نقطة طرفية | extremo | extremidade | extrémité | Endpunkt | конечная точка | uç nokta | điểm đầu mút | จุดปลาย | अंत बिंदु |
| titik tengah | midpoint | 中点 | 中點 | 中点 | 중점 | نقطة المنتصف | punto medio | ponto médio | milieu | Mittelpunkt | середина | orta nokta | trung điểm | จุดกึ่งกลาง | मध्य बिंदु |
| region | region | 区域 | 區域 | 領域 | 영역 | منطقة | región | região | région | Bereich | область | bölge | vùng | พื้นที่ | क्षेत्र |
| solid | solid | 实体 | 實體 | ソリッド | 솔리드 | مجسم | sólido | sólido | solide | Volumenkörper | тело | katı | khối đặc | ของแข็ง | ठोस |
| grup | group | 组 | 群組 | グループ | 그룹 | مجموعة | grupo | grupo | groupe | Gruppe | группа | grup | nhóm | กลุ่ม | समूह |
| komponen | component | 组件 | 元件 | コンポーネント | 컴포넌트 | مكوّن | componente | componente | composant | Komponente | компонент | bileşen | thành phần | คอมโพเนนต์ | घटक |
| pecah | explode | 分解 | 分解 | 分解 | 분해 | تفكيك | descomponer | explodir | éclater | Auflösen | разбить | dağıt | phân rã | แยก | विघटित करें |
| tag | tag | 标签 | 標籤 | タグ | 태그 | وسم | etiqueta | etiqueta | étiquette | Tag | тег | etiket | thẻ | แท็ก | टैग |
| outliner | outliner | 大纲 | 大綱 | アウトライナー | 아웃라이너 | المخطط | esquema | estrutura | structure | Gliederung | структура | ana hat | dàn ý | โครงร่าง | रूपरेखा |
| point cloud | point cloud | 点云 | 點雲 | 点群 | 포인트 클라우드 | سحابة نقاط | nube de puntos | nuvem de pontos | nuage de points | Punktwolke | облако точек | nokta bulutu | đám mây điểm | พอยต์คลาวด์ | पॉइंट क्लाउड |
| titik awan | cloud point | 点云点 | 點雲點 | 点群の点 | 클라우드 점 | نقطة سحابة | punto de la nube | ponto da nuvem | point du nuage | Wolkenpunkt | точка облака | bulut noktası | điểm đám mây | จุดคลาวด์ | क्लाउड बिंदु |
| snap | snap | 捕捉 | 鎖點 | スナップ | 스냅 | التقاط | ajuste | encaixe | accrochage | Fang | привязка | yakalama | bắt điểm | สแนป | स्नैप |
| tile | tile | 瓦片 | 圖磚 | タイル | 타일 | بلاطة | tesela | bloco | tuile | Kachel | тайл | karo | ô | ไทล์ | टाइल |
| origin proyek | project origin | 项目原点 | 專案原點 | プロジェクト原点 | 프로젝트 원점 | أصل المشروع | origen del proyecto | origem do projeto | origine du projet | Projektursprung | начало координат проекта | proje orijini | gốc dự án | จุดกำเนิดโปรเจกต์ | प्रोजेक्ट मूल बिंदु |
| potong area | slice area | 裁切区域 | 裁切區域 | 範囲切り出し | 영역 자르기 | قص منطقة | recortar área | recortar área | découper une zone | Bereich zuschneiden | обрезка области | alanı kes | cắt vùng | ตัดพื้นที่ | क्षेत्र काटें |
| garis panduan | guide | 参考线 | 參考線 | ガイド | 가이드 | خط إرشادي | guía | guia | guide | Hilfslinie | направляющая | kılavuz | đường gióng | เส้นไกด์ | मार्गदर्शक रेखा |
| sumbu | axis | 轴 | 軸 | 軸 | 축 | محور | eje | eixo | axe | Achse | ось | eksen | trục | แกน | अक्ष |
| ukur | tape measure | 测量 | 測量 | メジャー | 줄자 | شريط القياس | cinta métrica | trena | mètre ruban | Maßband | рулетка | şerit metre | thước dây | เทปวัด | मापने का फीता |
| cat | paint | 涂色 | 塗色 | ペイント | 페인트 | طلاء | pintar | pintar | peindre | Malen | покраска | boya | tô màu | ระบายสี | रंग भरें |
| tekstur | texture | 纹理 | 紋理 | テクスチャ | 텍스처 | نقشة | textura | textura | texture | Textur | текстура | doku | vân bề mặt | เท็กซ์เจอร์ | टेक्सचर |
| atap | roof | 屋顶 | 屋頂 | 屋根 | 지붕 | سقف | tejado | telhado | toit | Dach | крыша | çatı | mái | หลังคา | छत |
| atap datar | flat roof | 平屋顶 | 平屋頂 | 陸屋根 | 평지붕 | سقف مسطح | Cubierta plana | Telhado plano | Toit plat | Flachdach | Плоская крыша | Düz çatı | Mái bằng | หลังคาเรียบ | सपाट छत |
| atap sandar (shed) | shed roof | 单坡屋顶 | 單斜屋頂 | 片流れ屋根 | 외쪽지붕 | سقف مائل | Cubierta de un agua | Telhado de uma água | Toit à un pan | Pultdach | Односкатная крыша | Tek eğimli çatı | Mái một dốc | หลังคาเพิงหมาแหงน | एकल ढलान छत |
| atap pelana | gable roof | 双坡屋顶 | 雙坡屋頂 | 切妻屋根 | 박공지붕 | سقف جملوني | Cubierta a dos aguas | Telhado de duas águas | Toit à deux pans | Satteldach | Двускатная крыша | Beşik çatı | Mái hai dốc | หลังคาจั่ว | द्विढलान छत |
| atap perisai | hip roof | 四坡屋顶 | 四坡屋頂 | 寄棟屋根 | 모임지붕 | سقف رباعي | Cubierta a cuatro aguas | Telhado de quatro águas | Toit à croupes | Walmdach | Вальмовая крыша | Kırma çatı | Mái bốn dốc | หลังคาปั้นหยา | चार ढलान छत |
| atap mansard | mansard roof | 复折屋顶 | 複折屋頂 | マンサード屋根 | 맨사드 지붕 | سقف مانسارد | Cubierta mansarda | Telhado mansarda | Toit mansardé | Mansarddach | Мансардная крыша | Mansart çatı | Mái Mansard | หลังคาแมนซาร์ด | मैन्सार्ड छत |
| atap beberapa bagian | roof of several parts | 多部分屋顶 | 多部分屋頂 | 複数部分の屋根 | 여러 부분 지붕 | سقف من عدة أجزاء | tejado de varias partes | telhado de várias partes | toit en plusieurs parties | Dach aus mehreren Teilen | крыша из нескольких частей | birkaç parçalı çatı | mái nhiều phần | หลังคาหลายส่วน | कई भागों वाली छत |
| jendela | window | 窗 | 窗 | 窓 | 창문 | نافذة | ventana | janela | fenêtre | Fenster | окно | pencere | cửa sổ | หน้าต่าง | खिड़की |
| pintu | door | 门 | 門 | ドア | 문 | باب | puerta | porta | porte | Tür | дверь | kapı | cửa đi | ประตู | दरवाज़ा |
| bukaan (dinding) | opening | 洞口 | 洞口 | 開口 | 개구부 | فتحة | abertura | abertura | ouverture | Öffnung | проём | açıklık | lỗ mở | ช่องเปิด | ओपनिंग |
| ambang (tinggi) | sill (height) | 窗台高 | 窗台高 | 下端高さ | 하단 높이 | ارتفاع الجلسة | antepecho | peitoril | allège | Brüstungshöhe | высота подоконника | denizlik yüksekliği | bậu | ความสูงขอบล่าง | सिल ऊँचाई |
| teritisan | eave overhang | 出檐 | 出簷 | 軒の出 | 처마 돌출 | بروز الأفاف | alero | beiral | débord de toit | Dachüberstand | свес крыши | saçak çıkıntısı | mái hiên | ชายคายื่น | ओवरहैंग |
| langit-langit luar | outer ceiling | 外顶棚 | 外頂棚 | 外部天井 | 외부 천장 | سقف خارجي | techo exterior | forro externo | plafond extérieur | Außendecke | наружный потолок | dış tavan | trần ngoài | ฝ้าภายนอก | बाहरी छत-तल |
| boolean (tool) | Boolean (tool) | 布尔运算 | 布林運算 | ブーリアン | 불리언 | بولياني | Booleana | Booleana | Booléenne | Boolesche Operation | Булева операция | Boolean | Boolean | บูลีน | बूलियन |
| gabung (union) | union | 并集 | 聯集 | 結合 | 합집합 | اتحاد | unión | união | union | Vereinigung | объединение | birleşim | hợp | รวม | संघ |
| kurangi (subtract) | subtract | 差集 | 差集 | 減算 | 차집합 | طرح | sustracción | subtração | soustraction | Differenz | вычитание | çıkarma | trừ | ลบออก | घटाना |
| irisan (intersect) | intersect | 交集 | 交集 | 交差 | 교집합 | تقاطع | intersección | interseção | intersection | Schnittmenge | пересечение | kesişim | giao | ส่วนที่ทับกัน | प्रतिच्छेदन |
| pilih | select | 选择 | 選取 | 選択 | 선택 | تحديد | seleccionar | selecionar | sélectionner | Auswählen | выбор | seç | chọn | เลือก | चुनें |
| pindah | move | 移动 | 移動 | 移動 | 이동 | نقل | mover | mover | déplacer | Verschieben | перемещение | taşı | di chuyển | ย้าย | स्थानांतरित करें |
| putar | rotate | 旋转 | 旋轉 | 回転 | 회전 | تدوير | rotar | girar | pivoter | Drehen | поворот | döndür | xoay | หมุน | घुमाएँ |
| skala | scale | 缩放 | 縮放 | 尺度 | 크기 조정 | تحجيم | escalar | escala | mettre à l'échelle | Skalieren | масштаб | ölçekle | co giãn | ย่อขยาย | स्केल करें |
| cermin | mirror | 镜像 | 鏡射 | ミラー | 대칭 | انعكاس | reflejar | espelhar | miroir | Spiegeln | отражение | aynala | đối xứng | สะท้อน | दर्पण |
| busur derajat | protractor | 量角器 | 量角器 | 分度器 | 각도기 | المنقلة | Transportador | Transferidor | Rapporteur | Winkelmesser | Транспортир | İletki | Thước đo góc | ไม้โปรแทรกเตอร์ | चाँदा |
| hapus | erase | 擦除 | 擦除 | 消去 | 지우기 | مسح | borrar | apagar | effacer | Radieren | ластик | sil | xóa | ลบ | मिटाएँ |
| solid baru | new solid | 新实体 | 新實體 | 新しいソリッド | 새 솔리드 | مجسم جديد | sólido nuevo | novo sólido | nouveau solide | neuer Volumenkörper | новое тело | yeni katı | khối đặc mới | ของแข็งใหม่ | नया ठोस |
| tampilan atas / depan / kanan | top / front / right view | 顶 / 前 / 右 | 頂 / 前 / 右 | 上 / 正面 / 右 | 위 / 앞 / 오른쪽 | أعلى / أمام / يمين | superior / frontal / derecha | superior / frontal / direita | dessus / face / droite | Oben / Vorne / Rechts | сверху / спереди / справа | üst / ön / sağ | trên / trước / phải | บน / หน้า / ขวา | ऊपर / सामने / दाएँ |
| proyeksi perspektif | perspective projection | 透视 | 透視 | 透視投影 | 원근 투영 | منظور | Perspectiva | Perspectiva | Perspective | Perspektive | Перспектива | Perspektif | Phối cảnh | เปอร์สเปกทีฟ | परिप्रेक्ष्य |
| proyeksi paralel | parallel projection | 平行 | 平行 | 平行投影 | 평행 투영 | متوازٍ | Paralela | Paralela | Parallèle | Parallel | Параллельная | Paralel | Song song | ขนาน | समानांतर |
| gaya face: warna | shaded | 着色 | 著色 | シェーディング | 음영 | مظلل | Sombreado | Sombreado | Ombré | Schattiert | Затенение | Gölgeli | Tô màu | แรเงา | छायांकित |
| gaya face: tekstur | textured | 纹理 | 紋理 | テクスチャ | 텍스처 | بالخامة | Con texturas | Com texturas | Texturé | Texturiert | Текстуры | Dokulu | Vân bề mặt | พื้นผิว | टेक्सचर |
| gaya face: X-ray | X-ray | X 光 | X 光 | X線 | X선 | أشعة سينية | Rayos X | Raio X | Rayons X | Röntgen | Рентген | Röntgen | X-quang | เอกซเรย์ | एक्स-रे |
| gaya face: wireframe | wireframe | 线框 | 線框 | ワイヤーフレーム | 와이어프레임 | إطار سلكي | Alámbrico | Aramado | Filaire | Drahtgitter | Каркас | Tel kafes | Khung dây | โครงลวด | वायरफ़्रेम |
| kelas (LAS) | class (LAS) | 类别 | 類別 | クラス | 클래스 | الفئة | clase | classe | classe | Klasse | класс | sınıf | lớp | คลาส | वर्ग |
| sistem koordinat | coordinate reference system (CRS) | 坐标参考系 | 座標參考系 | 座標参照系 | 좌표 참조 시스템 | نظام الإحداثيات المرجعي | sistema de referencia de coordenadas | sistema de referência de coordenadas | système de référence de coordonnées | Koordinatenreferenzsystem | система координат | koordinat referans sistemi | hệ tọa độ tham chiếu | ระบบพิกัดอ้างอิง | निर्देशांक संदर्भ प्रणाली |
| easting / northing (E / N) | easting / northing (E / N) | 东向 / 北向 (E / N) | 東向 / 北向 (E / N) | 東距 / 北距 (E / N) | 동향 / 북향 (E / N) | الإحداثي الشرقي / الشمالي (E / N) | este / norte (E / N) | leste / norte (E / N) | est / nord (E / N) | Rechtswert / Hochwert (E / N) | восток / север (E / N) | doğu / kuzey (E / N) | hướng Đông / hướng Bắc (E / N) | ทิศตะวันออก / ทิศเหนือ (E / N) | पूर्व / उत्तर (E / N) |
| lintang / bujur | latitude / longitude | 纬度 / 经度 | 緯度 / 經度 | 緯度 / 経度 | 위도 / 경도 | خط العرض / خط الطول | latitud / longitud | latitude / longitude | latitude / longitude | Breite / Länge | широта / долгота | enlem / boylam | vĩ độ / kinh độ | ละติจูด / ลองจิจูด | अक्षांश / देशांतर |
| footprint bangunan | building footprint | 建筑轮廓 | 建築輪廓 | 建物フットプリント | 건물 풋프린트 | مخطط المبنى | huella de edificio | pegada de edifício | emprise de bâtiment | Gebäudegrundriss | контур здания | bina izi | dấu chân tòa nhà | ฟุตพรินต์อาคาร | इमारत फ़ुटप्रिंट |
| layer | layer | 图层 | 圖層 | レイヤー | 레이어 | طبقة | capa | camada | calque | Ebene | слой | katman | lớp | เลเยอร์ | लेयर |
| info entitas | entity info | 实体信息 | 實體資訊 | エンティティ情報 | 엔티티 정보 | معلومات الكيان | información de entidad | informações da entidade | infos de l'entité | Entitätsinfo | сведения об объекте | varlık bilgisi | thông tin thực thể | ข้อมูลเอนทิตี | इकाई जानकारी |
| atribut | attribute | 属性 | 屬性 | 属性 | 속성 | خاصية | atributo | atributo | attribut | Attribut | атрибут | öznitelik | thuộc tính | แอตทริบิวต์ | विशेषता |
| medan | terrain | 地形 | 地形 | 地形 | 지형 | تضاريس | terreno | terreno | terrain | Gelände | рельеф | arazi | địa hình | ภูมิประเทศ | भूभाग |
| DEM (model elevasi digital) | DEM (digital elevation model) | DEM（数字高程模型） | DEM（數值高程模型） | DEM（数値標高モデル） | DEM(수치 표고 모델) | DEM (نموذج الارتفاع الرقمي) | DEM (modelo digital de elevación) | DEM (modelo digital de elevação) | MNT (modèle numérique de terrain) | DGM (digitales Geländemodell) | ЦМР (цифровая модель рельефа) | DEM (sayısal yükseklik modeli) | DEM (mô hình độ cao số) | DEM (แบบจำลองความสูงเชิงเลข) | DEM (डिजिटल एलिवेशन मॉडल) |
| langkah grid | grid step | 网格步长 | 網格步距 | グリッド間隔 | 격자 간격 | خطوة الشبكة | paso de cuadrícula | passo da grade | pas de grille | Rasterschritt | шаг сетки | ızgara adımı | bước lưới | ระยะห่างกริด | ग्रिड चरण |
