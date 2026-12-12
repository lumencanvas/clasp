import { describe, it, expect } from 'vitest'
import { hashPassword, generateSalt } from '../crypto.js'

describe('crypto.js', () => {
  describe('hashPassword', () => {
    it('produces consistent output for same input', async () => {
      const salt = 'test-salt-123'
      const hash1 = await hashPassword('mypassword', salt)
      const hash2 = await hashPassword('mypassword', salt)
      expect(hash1).toBe(hash2)
    })

    it('produces different output for different passwords', async () => {
      const salt = 'same-salt'
      const hash1 = await hashPassword('password1', salt)
      const hash2 = await hashPassword('password2', salt)
      expect(hash1).not.toBe(hash2)
    })

    it('produces different output for different salts', async () => {
      const hash1 = await hashPassword('same-password', 'salt1')
      const hash2 = await hashPassword('same-password', 'salt2')
      expect(hash1).not.toBe(hash2)
    })

    it('returns a base64 string', async () => {
      const hash = await hashPassword('test', 'salt')
      expect(hash).toMatch(/^[A-Za-z0-9+/=]+$/)
    })
  })

  describe('generateSalt', () => {
    it('returns a base64 string', () => {
      const salt = generateSalt()
      expect(salt).toMatch(/^[A-Za-z0-9+/=]+$/)
    })

    it('generates unique salts', () => {
      const salt1 = generateSalt()
      const salt2 = generateSalt()
      expect(salt1).not.toBe(salt2)
    })
  })
})
