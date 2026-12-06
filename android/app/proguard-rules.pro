# gomobile bindings are called through JNI from the generated Java proxies.
-keep class go.** { *; }
-keep class mobile.** { *; }
-keepclassmembers class * implements mobile.Platform { *; }

# Components named in the manifest are kept by the default rules; the report provider is read
# by name from the manifest too.
