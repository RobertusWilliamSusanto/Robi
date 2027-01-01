# Keep Android manifest components invoked by the OS.
-keep class dev.robi.link.ui.** extends android.app.Activity { *; }
-keep class dev.robi.link.service.** extends android.service.quicksettings.TileService { *; }
-keep class dev.robi.link.service.** extends android.app.Service { *; }
-keep class dev.robi.link.island.** extends android.app.Service { *; }
-keep class dev.robi.link.island.RobiNotificationListenerService { *; }

# Keep QRCodeReader entry points used by QrScanActivity; unused 1D formats are shrunk by R8.
-keep class com.google.zxing.qrcode.QRCodeReader { *; }
-dontwarn com.google.zxing.**
