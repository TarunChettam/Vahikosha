# kotlinx.serialization models in :core
-keepclassmembers class in.vahikosha.core.** { *; }
-keep,includedescriptorclasses class in.vahikosha.core.**$$serializer { *; }

# SQLCipher is reached from native code
-keep class net.zetetic.database.** { *; }
-keep class androidx.sqlite.** { *; }
