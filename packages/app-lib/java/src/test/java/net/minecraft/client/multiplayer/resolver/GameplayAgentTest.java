package net.minecraft.client.multiplayer.resolver;

import static org.junit.jupiter.api.Assertions.*;

import java.io.IOException;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.Optional;
import net.minecraft.network.ServerConnectionDetails;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.BeforeEach;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

/** The Gradle test JVM loads the packaged agent and transforms the small fixtures below. */
class GameplayAgentTest {
    private static final String PROPERTY = "modbridge.gameplayConfig";
    private static final String HASHED_HOST = "sha256:1e679ba263161ec11c201bbaff216c12f2ff6931e3b3d4d542b6ae6a82c49f11";
    private final ServerNameResolver resolver = new ServerNameResolver();
    private final ServerAddress saved = new ServerAddress("Mc.Example.Net.", 25565);
    private Path config;

    @BeforeEach
    void setUp(@TempDir Path directory) {
        config = directory.resolve("gameplay config");
        System.setProperty(PROPERTY, config.toString());
    }

    @AfterEach
    void reset() {
        System.clearProperty(PROPERTY);
    }

    @Test
    void resolvesEveryNewOrEditedServerWithoutChangingTheHandshake() throws IOException {
        configure("mc.example.net\n25113\n45678\n");
        InetSocketAddress local = resolve(saved);
        assertEquals("127.0.0.1", local.getAddress().getHostAddress());
        assertEquals(45678, local.getPort());
        assertEquals("Mc.Example.Net.", local.getHostName());
        assertEquals(0, resolver.vanillaCalls);

        configure("mc.example.net.\r\n25113\r\n45679\r\n");
        ServerAddress edited = new ServerAddress("mc.example.net", 25113);
        InetSocketAddress next = resolve(edited);
        assertEquals(45679, next.getPort());
        assertEquals(0, resolver.vanillaCalls);

        configure("");
        assertEquals(
                "Mc.Example.Net.", saved.createConnectionDetails(local).endpoint.getHostName());
        assertEquals(25565, saved.createConnectionDetails(local).endpoint.getPort());
        assertEquals(25113, edited.createConnectionDetails(next).endpoint.getPort());
        assertFalse(resolver.resolveAddress(edited).isPresent());
        assertEquals(1, resolver.vanillaCalls);
    }

    @Test
    void matchesHashedHostnameForPingAndJoinAndKeepsOriginalHandshake() throws IOException {
        configure(HASHED_HOST + "\n25113\n45678\n");
        ServerAddress direct = new ServerAddress("mc.example.net", 25113);
        for (ServerAddress address : new ServerAddress[] {saved, direct}) {
            InetSocketAddress local = resolve(address);
            assertEquals("127.0.0.1", local.getAddress().getHostAddress());
            assertEquals(45678, local.getPort());
            InetSocketAddress handshake = address.createConnectionDetails(local).endpoint;
            assertEquals(address.getHost(), handshake.getHostName());
            assertEquals(address.getPort(), handshake.getPort());
        }
        assertEquals(0, resolver.vanillaCalls);
        assertFalse(resolver.resolveAddress(new ServerAddress("other.example.net", 25565))
                .isPresent());
        assertFalse(resolver.resolveAddress(new ServerAddress("mc.example.net", 25114))
                .isPresent());
        assertEquals(2, resolver.vanillaCalls);
    }

    @Test
    void malformedOrChangedHashNeverMatches() throws IOException {
        for (String selector : new String[] {
            "sha256:",
            HASHED_HOST + "0",
            HASHED_HOST.replace('e', 'E'),
            HASHED_HOST.replace('1', '0'),
            HASHED_HOST.replace('1', 'x')
        }) {
            configure(selector + "\n25113\n45678\n");
            assertFalse(resolver.resolveAddress(saved).isPresent());
        }
        assertEquals(5, resolver.vanillaCalls);
    }

    @Test
    void unrelatedServersKeepTheirOwnResolverAndHandshake() throws IOException {
        configure("mc.example.net\n25113\n45678\n");
        for (String host : new String[] {"evilmc.example.net", "mc.example.net.invalid", "mc.example.net..", ""}) {
            assertFalse(resolver.resolveAddress(new ServerAddress(host, 25565)).isPresent());
        }
        assertFalse(resolver.resolveAddress(new ServerAddress("mc.example.net", 25114))
                .isPresent());
        assertEquals(5, resolver.vanillaCalls);
        InetSocketAddress ordinary = new InetSocketAddress("127.0.0.1", 45678);
        assertSame(ordinary, saved.createConnectionDetails(ordinary).endpoint);
    }

    @Test
    void missingOrInvalidConfigurationUsesVanillaResolution() throws IOException {
        assertFalse(resolver.resolveAddress(saved).isPresent());
        for (String text : new String[] {
            "",
            "mc.example.net\n25113",
            "mc.example.net\n0\n45678",
            "mc.example.net\n25113\n65536",
            "mc.example.net\n25113\n-1",
            "mc.example.net\n25113\n45678\nextra"
        }) {
            configure(text);
            assertFalse(resolver.resolveAddress(saved).isPresent());
        }
        System.clearProperty(PROPERTY);
        assertFalse(resolver.resolveAddress(saved).isPresent());
        assertEquals(8, resolver.vanillaCalls);
    }

    @Test
    void honorsMinecraftAddressChecks() throws IOException {
        configure("mc.example.net\n25113\n45678\n");
        resolver.allowOriginal = false;
        assertFalse(resolver.resolveAddress(saved).isPresent());
        resolver.allowOriginal = true;
        resolver.allowResolved = false;
        assertFalse(resolver.resolveAddress(saved).isPresent());
        assertEquals(0, resolver.vanillaCalls);
    }

    private void configure(String text) throws IOException {
        Files.write(config, text.getBytes(StandardCharsets.UTF_8));
    }

    private InetSocketAddress resolve(ServerAddress address) {
        return resolver.resolveAddress(address).orElseThrow(AssertionError::new).asInetSocketAddress();
    }
}

final class ServerAddress {
    private final String host;
    private final int port;

    ServerAddress(String host, int port) {
        this.host = host;
        this.port = port;
    }

    String getHost() {
        return host;
    }

    int getPort() {
        return port;
    }

    ServerConnectionDetails createConnectionDetails(InetSocketAddress socket) {
        return new ServerConnectionDetails(socket);
    }
}

interface ResolvedServerAddress {
    InetSocketAddress asInetSocketAddress();

    static ResolvedServerAddress from(InetSocketAddress socket) {
        return () -> socket;
    }
}

interface AddressCheck {
    boolean isAllowed(ServerAddress address);

    boolean isAllowed(ResolvedServerAddress address);
}

final class ServerNameResolver implements AddressCheck {
    private final AddressCheck addressCheck = this;
    boolean allowOriginal = true;
    boolean allowResolved = true;
    int vanillaCalls;

    @Override
    public boolean isAllowed(ServerAddress address) {
        return allowOriginal;
    }

    @Override
    public boolean isAllowed(ResolvedServerAddress address) {
        return allowResolved;
    }

    Optional<ResolvedServerAddress> resolveAddress(ServerAddress address) {
        vanillaCalls++;
        return Optional.empty();
    }
}
