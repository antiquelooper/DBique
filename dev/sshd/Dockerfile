# SSH bastion for the tunnel tests. Dev-only: password login and the generated keys.
FROM alpine:3.21
RUN apk add --no-cache openssh-server openssh-keygen \
 && ssh-keygen -A \
 && adduser -D -s /bin/sh dbique \
 && echo "dbique:dbique" | chpasswd
COPY sshd_config /etc/ssh/sshd_config
COPY entrypoint.sh /entrypoint.sh
# The checkout may have CRLF line endings.
RUN sed -i 's/\r$//' /entrypoint.sh /etc/ssh/sshd_config && chmod +x /entrypoint.sh
EXPOSE 22
ENTRYPOINT ["/entrypoint.sh"]
