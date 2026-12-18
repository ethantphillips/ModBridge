package net.minecraft.network;

import java.net.InetSocketAddress;

/** Captures the endpoint Minecraft 26.4 would use when building its handshake. */
public final class ServerConnectionDetails {
    public final InetSocketAddress endpoint;

    public ServerConnectionDetails(InetSocketAddress endpoint) {
        this.endpoint = endpoint;
    }
}
