UPDATE products p SET price = p.price * 0.9, updated_at = NOW() WHERE p.stock > 100 AND p.category = 'garden'
