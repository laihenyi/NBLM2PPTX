# NBLM2PPTX 隱私權政策 / Privacy Policy

最後更新：2026-12-09

## 繁體中文

NBLM2PPTX（macOS app，bundle id `com.yikai.nblm2pptx`）不收集任何個人資料。開發者沒有伺服器，不會收到你的檔案或任何資料。

- **轉換在本機完成**：你加入的 PDF、辨識出的文字與產生的 PowerPoint 檔，只在你的 Mac 上處理與儲存，不會上傳到任何伺服器（除非你啟用下方的選用雲端模式）。
- **網路連線**：第一次使用時，從 Hugging Face（huggingface.co）下載 AI 模型檔（約 253 MB）。這個請求只下載公開的模型檔，不包含你的檔案或任何識別資訊。
- **選用的雲端模式（預設關閉）**：只有在你於「進階設定」勾選「用 Nano Banana 3 拆解圖層」、閱讀並同意資料傳送說明、並填入你自己的 Google Gemini API Key 之後才會連線。轉換時，App 把所選 PDF 每一頁的畫面影像與拆解指令，直接送到 Google Gemini API（generativelanguage.googleapis.com），以你的 API Key 處理，適用你與 Google 之間的條款及 Google 的隱私權政策；開發者不會收到這些資料。費用由你的 Google 帳號支付。金鑰存在 macOS 鑰匙圈，只用於呼叫 Google Gemini API，按「刪除金鑰」即移除。頁面影像與回傳的圖層暫存在 App 的快取資料夾；超過 7 天的項目會在下次開啟 App 時自動刪除，也可以隨時按「清除雲端快取」刪除。取消勾選即停止傳送，下次啟用會重新詢問。
- **沒有帳號、沒有追蹤**：不需要登入，沒有分析或廣告 SDK，不使用 cookie 或裝置識別碼。
- **檔案存取**：App 在沙盒中執行，只能讀取你拖入或在面板中選擇的 PDF，只能寫入你在面板中選擇的資料夾。模型存放在 App 自己的容器內。

如有疑問，請在 <https://github.com/laihenyi/NBLM2PPTX/issues> 提出。

## English

NBLM2PPTX (macOS app, bundle id `com.yikai.nblm2pptx`) does not collect any personal data. The developer runs no server and never receives your files or any other data.

- **Conversion is local**: the PDFs you add, the recognized text and the PowerPoint files it produces are processed and stored only on your Mac. Nothing is uploaded to any server (unless you turn on the optional cloud mode below).
- **Network use**: on first use the app downloads AI model files (about 253 MB) from Hugging Face (huggingface.co). This request only fetches public model files; it contains none of your files and no identifying information.
- **Optional cloud mode (off by default)**: the app connects only after you check “Split into layers with Nano Banana 3” (「用 Nano Banana 3 拆解圖層」) under Advanced Settings, read and agree to the data-transfer notice, and enter your own Google Gemini API key. During conversion, the app sends an image of each page of the selected PDF, together with the layering instructions, directly to the Google Gemini API (generativelanguage.googleapis.com). The request is processed under your API key and is governed by the terms between you and Google and by Google’s privacy policy; the developer never receives this data. Charges are billed to your Google account. The key is stored in the macOS Keychain, is used only to call the Google Gemini API, and is removed when you click “Delete key” (「刪除金鑰」). Page images and the returned layers are kept in the app’s cache folder; items older than 7 days are deleted automatically the next time you open the app, and you can delete them at any time with “Clear cloud cache” (「清除雲端快取」). Unchecking the option stops all transfers, and the app asks again the next time you turn it on.
- **No account, no tracking**: no sign-in, no analytics or advertising SDKs, no cookies or device identifiers.
- **File access**: the app runs in the App Sandbox. It can read only the PDFs you drop in or choose in an Open panel, and write only to a folder you choose in a folder panel. Models are kept inside the app's own container.

Questions: <https://github.com/laihenyi/NBLM2PPTX/issues>
