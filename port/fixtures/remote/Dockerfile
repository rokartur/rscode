# sshd for the Remote-SSH end-to-end run (port/tools/remote-fixture). Key-only auth for user `test`; the public key
# arrives at start through $VSR_AUTHORIZED_KEY (entrypoint.sh), so no key material is in the image or the repo.
# debian bookworm = glibc 2.36, above the 2.28 the REH tarball (port/tools/build-reh, upstream's remote sysroot) needs.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server procps wget ca-certificates \
 && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd \
 && useradd -m -s /bin/bash test && mkdir -p /home/test/.ssh \
 && printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\nAllowTcpForwarding yes\nPubkeyAuthentication yes\n' > /etc/ssh/sshd_config.d/vsr.conf
COPY proj /home/test/proj
COPY entrypoint.sh /entrypoint.sh
RUN chown -R test:test /home/test && chmod 700 /home/test/.ssh && chmod 755 /entrypoint.sh
EXPOSE 22
ENTRYPOINT ["/entrypoint.sh"]
