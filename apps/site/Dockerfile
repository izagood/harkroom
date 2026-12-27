# harkroom.com 소개 페이지 이미지. 빌드 컨텍스트는 이 폴더(apps/site)다.
#   docker build -t harkroom-site apps/site && docker run --rm -p 8080:8080 harkroom-site
FROM node:22-alpine@sha256:1314fb30ec37592d5845e5a160d522c0e680972aa534549940b8d73bde88481a AS build
WORKDIR /site
COPY build.mjs ./
COPY src ./src
RUN node build.mjs

# 비루트(uid 101)·8080 으로 도는 nginx. 쿠버네티스에서 runAsNonRoot·readOnlyRootFilesystem(+ /tmp emptyDir)을 걸어도 된다.
# 베이스 이미지는 legal 과 같은 digest 로 핀한다(멀티 아키텍처 index digest).
FROM nginxinc/nginx-unprivileged:1.29-alpine@sha256:0c79d56aee561a1d81c63f00eee5fb5fe29279560cdc55e91425133104c7fbe6
COPY nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=build /site/dist /usr/share/nginx/html
EXPOSE 8080
