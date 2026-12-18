package com.modrinth.theseus.agent;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.UnknownHostException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.InvalidPathException;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.List;
import java.util.Locale;

/** The loopback socket belongs to one resolution. It never replaces a saved server entry. */
public final class GameplayRoute extends InetSocketAddress {
    private static final long serialVersionUID = 1L;
    static final String CONFIG_PROPERTY = "modbridge.gameplayConfig";
    private static final String HASH_PREFIX = "sha256:";
    private final int requestedPort;

    private GameplayRoute(String host, int requestedPort, int localPort) throws UnknownHostException {
        super(InetAddress.getByAddress(host, new byte[] {127, 0, 0, 1}), localPort);
        this.requestedPort = requestedPort;
    }

    /** Called for every server-list ping and connection, including the first ping after adding or editing a server. */
    public static InetSocketAddress onServerResolve(String host, int port) {
        try {
            String config = System.getProperty(CONFIG_PROPERTY);
            if (config == null || host == null || withoutRootDot(host).isEmpty()) {
                return null;
            }
            Path path = Paths.get(config);
            if (!path.isAbsolute() || !Files.isRegularFile(path) || Files.size(path) > 512) {
                return null;
            }
            List<String> fields = Files.readAllLines(path, StandardCharsets.UTF_8);
            if (fields.size() != 3 || !matchesHost(host, fields.get(0))) {
                return null;
            }
            int serverPort = parsePort(fields.get(1));
            int localPort = parsePort(fields.get(2));
            if (serverPort == 0 || localPort == 0 || (port != 25565 && port != serverPort)) {
                return null;
            }
            return new GameplayRoute(host, port, localPort);
        } catch (IOException | InvalidPathException | SecurityException | NoSuchAlgorithmException ignored) {
            return null;
        }
    }

    /**
     * Minecraft 26.4 constructs the handshake from the resolved endpoint. Present the entered port here
     * to preserve virtual-host routing and avoid adding a spurious SRV redirect to the query properties.
     */
    public static InetSocketAddress forHandshake(InetSocketAddress socket) {
        if (socket instanceof GameplayRoute) {
            return new InetSocketAddress(socket.getAddress(), ((GameplayRoute) socket).requestedPort);
        }
        return socket;
    }

    private static String withoutRootDot(String host) {
        return host.endsWith(".") ? host.substring(0, host.length() - 1) : host;
    }

    /** Minecraft's getHost() already supplies the ASCII hostname. Hash locally without resolving it. */
    private static boolean matchesHost(String host, String selector) throws NoSuchAlgorithmException {
        String name = withoutRootDot(host);
        if (!selector.startsWith(HASH_PREFIX)) {
            return name.equalsIgnoreCase(withoutRootDot(selector));
        }
        if (selector.length() != HASH_PREFIX.length() + 64
                || !StandardCharsets.US_ASCII.newEncoder().canEncode(name)) {
            return false;
        }
        byte[] digest = MessageDigest.getInstance("SHA-256")
                .digest(name.toLowerCase(Locale.ROOT).getBytes(StandardCharsets.US_ASCII));
        StringBuilder expected = new StringBuilder(HASH_PREFIX);
        for (byte value : digest) {
            expected.append(Character.forDigit((value & 0xff) >>> 4, 16));
            expected.append(Character.forDigit(value & 0xf, 16));
        }
        return selector.contentEquals(expected);
    }

    private static int parsePort(String value) {
        if (!value.matches("[0-9]{1,5}")) {
            return 0;
        }
        int port = Integer.parseInt(value);
        return port <= 65535 ? port : 0;
    }
}
