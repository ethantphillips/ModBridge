package com.modrinth.theseus.agent.transformers;

import com.modrinth.theseus.agent.GameplayRoute;
import java.util.Map;
import org.objectweb.asm.Label;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.ClassNode;
import org.objectweb.asm.tree.MethodNode;

/** Targets only Minecraft's named client resolver and its handshake builder. */
public final class GameplayTransformer extends ClassNodeTransformer {
    private static final String PACKAGE = "net/minecraft/client/multiplayer/resolver/";
    private static final String RESOLVER = PACKAGE + "ServerNameResolver";
    private static final String ADDRESS = PACKAGE + "ServerAddress";
    private static final String RESOLVED = PACKAGE + "ResolvedServerAddress";
    private static final String CHECK = PACKAGE + "AddressCheck";
    private static final String SOCKET = "java/net/InetSocketAddress";
    private static final String ROUTE = Type.getInternalName(GameplayRoute.class);

    public static void register(Map<String, ClassTransformer> transformers) {
        GameplayTransformer transformer = new GameplayTransformer();
        transformers.put(RESOLVER, transformer);
        transformers.put(ADDRESS, transformer);
    }

    @Override
    protected boolean transform(ClassNode owner) {
        for (MethodNode method : owner.methods) {
            if ((method.access & (Opcodes.ACC_STATIC | Opcodes.ACC_ABSTRACT | Opcodes.ACC_NATIVE)) != 0) {
                continue;
            }
            if (owner.name.equals(RESOLVER)
                    && method.name.equals("resolveAddress")
                    && method.desc.equals("(L" + ADDRESS + ";)Ljava/util/Optional;")
                    && owner.fields.stream()
                            .anyMatch(field ->
                                    field.name.equals("addressCheck") && field.desc.equals("L" + CHECK + ";"))) {
                addResolveListener(method);
                return true;
            }
            if (owner.name.equals(ADDRESS)
                    && method.name.equals("createConnectionDetails")
                    && method.desc.equals("(L" + SOCKET + ";)Lnet/minecraft/network/ServerConnectionDetails;")) {
                MethodNode prefix = new MethodNode();
                prefix.visitVarInsn(Opcodes.ALOAD, 1);
                prefix.visitMethodInsn(
                        Opcodes.INVOKESTATIC, ROUTE, "forHandshake", "(L" + SOCKET + ";)L" + SOCKET + ";", false);
                prefix.visitVarInsn(Opcodes.ASTORE, 1);
                method.instructions.insert(prefix.instructions);
                return true;
            }
        }
        return false;
    }

    /** Keep the original DNS and SRV path intact for nonmatches, and apply both vanilla address checks to matches. */
    private static void addResolveListener(MethodNode method) {
        MethodNode prefix = new MethodNode();
        Label vanilla = new Label();
        Label denied = new Label();
        prefix.visitVarInsn(Opcodes.ALOAD, 1);
        prefix.visitMethodInsn(Opcodes.INVOKEVIRTUAL, ADDRESS, "getHost", "()Ljava/lang/String;", false);
        prefix.visitVarInsn(Opcodes.ALOAD, 1);
        prefix.visitMethodInsn(Opcodes.INVOKEVIRTUAL, ADDRESS, "getPort", "()I", false);
        prefix.visitMethodInsn(
                Opcodes.INVOKESTATIC, ROUTE, "onServerResolve", "(Ljava/lang/String;I)L" + SOCKET + ";", false);
        prefix.visitInsn(Opcodes.DUP);
        prefix.visitJumpInsn(Opcodes.IFNULL, vanilla);
        prefix.visitMethodInsn(Opcodes.INVOKESTATIC, RESOLVED, "from", "(L" + SOCKET + ";)L" + RESOLVED + ";", true);
        prefix.visitVarInsn(Opcodes.ASTORE, 2);
        checkAddress(prefix, 1, ADDRESS, denied);
        checkAddress(prefix, 2, RESOLVED, denied);
        prefix.visitVarInsn(Opcodes.ALOAD, 2);
        prefix.visitMethodInsn(
                Opcodes.INVOKESTATIC, "java/util/Optional", "of", "(Ljava/lang/Object;)Ljava/util/Optional;", false);
        prefix.visitInsn(Opcodes.ARETURN);
        prefix.visitLabel(denied);
        prefix.visitFrame(Opcodes.F_SAME, 0, null, 0, null);
        prefix.visitMethodInsn(Opcodes.INVOKESTATIC, "java/util/Optional", "empty", "()Ljava/util/Optional;", false);
        prefix.visitInsn(Opcodes.ARETURN);
        prefix.visitLabel(vanilla);
        prefix.visitFrame(Opcodes.F_SAME1, 0, null, 1, new Object[] {SOCKET});
        prefix.visitInsn(Opcodes.POP);
        method.instructions.insert(prefix.instructions);
    }

    private static void checkAddress(MethodNode prefix, int slot, String addressType, Label denied) {
        prefix.visitVarInsn(Opcodes.ALOAD, 0);
        prefix.visitFieldInsn(Opcodes.GETFIELD, RESOLVER, "addressCheck", "L" + CHECK + ";");
        prefix.visitVarInsn(Opcodes.ALOAD, slot);
        prefix.visitMethodInsn(Opcodes.INVOKEINTERFACE, CHECK, "isAllowed", "(L" + addressType + ";)Z", true);
        prefix.visitJumpInsn(Opcodes.IFEQ, denied);
    }
}
