package dev.robi.link.net

import dev.robi.link.crypto.LinkCrypto
import java.net.URLDecoder
import java.util.Base64

data class PairingInfo(
    val ip: String,
    val port: Int,
    val psk: ByteArray,
    val fingerprint: String,
    val pcName: String,
) {
    fun wipePsk() {
        psk.fill(0)
    }
}

object PairingUri {
    fun isRfc1918Ipv4(ip: String): Boolean {
        val parts = ip.trim().split('.')
        if (parts.size != 4) return false
        val octets = IntArray(4)
        for (i in 0..3) {
            val s = parts[i]
            if (s.isEmpty() || s.length > 3 || s.any { !it.isDigit() }) return false
            val v = s.toIntOrNull() ?: return false
            if (v !in 0..255) return false
            octets[i] = v
        }
        val a = octets[0]
        val b = octets[1]
        return a == 10 || (a == 172 && b in 16..31) || (a == 192 && b == 168)
    }

    fun base64UrlDecodeNoPad(input: String): ByteArray {
        require(input.isNotEmpty() && !input.contains('=')) { "Invalid base64url PSK" }
        return Base64.getUrlDecoder().decode(input)
    }

    fun fingerprintHex8(psk: ByteArray): String =
        LinkCrypto.sha256(psk).copyOfRange(0, 4).joinToString("") { "%02x".format(it) }

    fun parse(rawUri: String): PairingInfo {
        val trimmed = rawUri.trim()
        require(trimmed.startsWith("robilink://v1?")) { "Invalid Robi Link URI scheme" }
        val query = trimmed.substringAfter('?')
        val params = mutableMapOf<String, String>()
        for (pair in query.split('&')) {
            val eq = pair.indexOf('=')
            if (eq > 0) {
                val k = pair.substring(0, eq)
                val v = URLDecoder.decode(pair.substring(eq + 1), "UTF-8")
                params[k] = v
            }
        }
        val ip = params["ip"].orEmpty()
        require(isRfc1918Ipv4(ip)) { "IP must be a private LAN IPv4 (RFC 1918)" }
        val port = params["port"]?.toIntOrNull() ?: throw IllegalArgumentException("Invalid port")
        require(port in 1024..65535) { "Port must be in 1024..65535" }
        val psk = base64UrlDecodeNoPad(params["psk"].orEmpty())
        require(psk.size == 32) { "PSK must be exactly 32 bytes" }
        val fp = params["fp"].orEmpty().lowercase()
        val expectedFp = fingerprintHex8(psk)
        require(fp == expectedFp) { "Key fingerprint mismatch" }
        val pcName = params["name"].orEmpty().ifBlank { "Robi-PC" }.take(32)
        return PairingInfo(ip, port, psk, fp, pcName)
    }
}
