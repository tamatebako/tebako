FROM docker.io/library/alpine:3.21
RUN mkdir -p /app
COPY hello.sh /app/hello.sh
RUN chmod +x /app/hello.sh
ENTRYPOINT ["/app/hello.sh"]
