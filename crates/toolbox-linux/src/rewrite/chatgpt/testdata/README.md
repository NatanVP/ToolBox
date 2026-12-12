# Dados de teste

`test-only-rsa2048.pk8` é uma chave privada RSA 2048 (PKCS#8, DER) gerada com
`openssl genpkey` **só para os testes** de `oauth.rs`. Ela assina JWTs falsos e
monta o JWKS correspondente dentro de `#[cfg(test)]`.

- Não protege nada e não é usada pelo ToolBox em execução.
- Não confie nela para nada: ela é pública neste repositório.
- Fica versionada porque o `ring`, a única biblioteca de criptografia do projeto,
  não gera chaves RSA, e gerar a chave no teste exigiria uma dependência nova.

Para trocar a chave:

```sh
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -outform DER \
  -out test-only-rsa2048.pk8
```
