FROM busybox:1.37
COPY index.html report.md tile.json /srv/
WORKDIR /srv
EXPOSE 8080
CMD ["/bin/busybox", "httpd", "-f", "-p", "8080", "-h", "/srv"]
